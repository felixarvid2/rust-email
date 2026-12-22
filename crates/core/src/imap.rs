//! One connection to a mail server for reading. Always over TLS, and always
//! logged in with a token (XOAUTH2), never with a password.

use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;

use async_imap::types::{Fetch, Flag, NameAttribute};
use async_imap::{Authenticator, Client, Session};
use futures::{Stream, StreamExt as _};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use crate::provider::{Security, Server};
use crate::secrets::Secret;
use crate::store::{Arrived, Flags, Role};
use crate::tr;

const PATIENCE: Duration = Duration::from_secs(60);

/// What is needed to show a message in the list, sort it and judge it.
/// RECEIVED carries the server's own marks, which tell messages apart.
const HEAD: &str = "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER.FIELDS (RECEIVED AUTHENTICATION-RESULTS FROM SENDER TO CC REPLY-TO SUBJECT DATE MESSAGE-ID IN-REPLY-TO REFERENCES LIST-ID LIST-POST LIST-UNSUBSCRIBE LIST-UNSUBSCRIBE-POST PRECEDENCE AUTO-SUBMITTED CONTENT-TYPE)])";

#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// The connection is lost: begin again.
    Net(String),
    /// The server does not accept the login.
    Login(String),
    /// The server says no to this, but listens still.
    No(String),
    /// Something is wrong on this computer.
    Here(String),
}

impl Fail {
    pub fn words(&self) -> &str {
        match self {
            Self::Net(s) | Self::Login(s) | Self::No(s) | Self::Here(s) => s,
        }
    }
}

impl From<String> for Fail {
    fn from(s: String) -> Self {
        Self::Here(s)
    }
}

fn away() -> Fail {
    Fail::Net(tr("Ingen kontakt med e-postservern", "No contact with the mail server").into())
}

impl From<async_imap::error::Error> for Fail {
    fn from(e: async_imap::error::Error) -> Self {
        use async_imap::error::Error;
        match e {
            Error::No(s) | Error::Bad(s) => Self::No(crate::address::clean(&s).chars().take(200).collect()),
            Error::Validate(e) => Self::No(e.to_string()),
            _ => away(),
        }
    }
}

async fn within<T, E: Into<Fail>>(f: impl Future<Output = Result<T, E>>) -> Result<T, Fail> {
    match tokio::time::timeout(PATIENCE, f).await {
        Ok(r) => r.map_err(Into::into),
        Err(_) => Err(away()),
    }
}

/// Everything in a stream, as long as it keeps coming.
async fn all<T>(s: impl Stream<Item = async_imap::error::Result<T>>) -> Result<Vec<T>, Fail> {
    let mut s = std::pin::pin!(s);
    let mut v = vec![];
    while let Some(r) = tokio::time::timeout(PATIENCE, s.next()).await.map_err(|_| away())? {
        v.push(r?);
    }
    Ok(v)
}

pub trait Io: AsyncRead + AsyncWrite + Unpin + Debug + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Debug + Send> Io for T {}
pub type Wire = Box<dyn Io>;

async fn wire(s: &Server) -> Result<Wire, Fail> {
    let tcp = within(async { TcpStream::connect((s.host.as_str(), s.port)).await.map_err(|_| away()) }).await?;
    let _ = tcp.set_nodelay(true);
    match s.security {
        Security::Tls => {
            use rustls_platform_verifier::BuilderVerifierExt as _;
            let wrong = |e: rustls::Error| Fail::Here(e.to_string());
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(wrong)?
                .with_platform_verifier()
                .map_err(wrong)?
                .with_no_client_auth();
            let name = rustls::pki_types::ServerName::try_from(s.host.clone()).map_err(|e| Fail::Here(e.to_string()))?;
            let tls = within(async {
                tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp).await.map_err(|e| {
                    if e.get_ref().is_some_and(|e| e.is::<rustls::Error>()) {
                        Fail::Net(format!(
                            "{} ({e})",
                            tr(
                                "Servern kunde inte visa vem den är, så Kuvert avbröt",
                                "The server could not prove who it is, so Kuvert stopped"
                            )
                        ))
                    } else {
                        away()
                    }
                })
            })
            .await?;
            Ok(Box::new(tls))
        }
        // Reading mail never begins without encryption
        Security::StartTls => Err(Fail::Here("STARTTLS".into())),
        #[cfg(any(test, feature = "test-server"))]
        Security::None => Ok(Box::new(tcp)),
    }
}

struct Token<'a> {
    email: &'a str,
    token: &'a Secret,
    sent: bool,
}

impl Authenticator for Token<'_> {
    type Response = Vec<u8>;

    fn process(&mut self, _: &[u8]) -> Vec<u8> {
        if std::mem::replace(&mut self.sent, true) {
            // What comes second is why it was refused: an empty answer ends it
            return vec![];
        }
        format!("user={}\x01auth=Bearer {}\x01\x01", self.email, self.token.as_str()).into_bytes()
    }
}

pub struct Conn {
    /// None while it is being waited on, and after a failure there.
    session: Option<Session<Wire>>,
    can_move: bool,
    can_idle: bool,
    can_expunge: bool,
    selected: Option<String>,
}

/// How a wait ended.
pub enum Wake<T> {
    Mail,
    Time,
    Asked(T),
}

impl Conn {
    pub async fn open(server: &Server, email: &str, token: &Secret) -> Result<Self, Fail> {
        let mut client = Client::new(wire(server).await?);
        within(async { client.read_response().await.map_err(|_| away())?.ok_or_else(away) }).await?;
        let session = tokio::time::timeout(PATIENCE, client.authenticate("XOAUTH2", Token { email, token, sent: false }))
            .await
            .map_err(|_| away())?;
        let mut session = session.map_err(|(e, _)| match Fail::from(e) {
            Fail::No(s) => Fail::Login(s),
            f => f,
        })?;
        let caps = within(session.capabilities()).await?;
        let has = |c: &str| caps.iter().any(|k| matches!(k, async_imap::types::Capability::Atom(a) if a.eq_ignore_ascii_case(c)));
        Ok(Self { can_move: has("MOVE"), can_idle: has("IDLE"), can_expunge: has("UIDPLUS"), session: Some(session), selected: None })
    }

    fn s(&mut self) -> Result<&mut Session<Wire>, Fail> {
        // What the server says besides is fetched when it is needed
        let s = self.session.as_mut().ok_or_else(away)?;
        while s.unsolicited_responses.try_recv().is_ok() {}
        Ok(s)
    }

    /// (name, title, role)
    pub async fn folders(&mut self) -> Result<Vec<(String, String, Role)>, Fail> {
        let names = all(within(self.s()?.list(Some(""), Some("*"))).await?).await?;
        let mut v: Vec<(String, String, Role)> = vec![];
        for n in &names {
            let attributes = n.attributes();
            if attributes.contains(&NameAttribute::NoSelect)
                || attributes.iter().any(|a| matches!(a, NameAttribute::Flagged | NameAttribute::Extension(_)) && is_virtual(a))
            {
                continue;
            }
            let title = decode_name(n.name());
            let title = n.delimiter().map_or(title.clone(), |d| {
                title
                    .strip_prefix("[Gmail]")
                    .or(title.strip_prefix("[Google Mail]"))
                    .unwrap_or(&title)
                    .trim_start_matches(d)
                    .replace(d, " / ")
            });
            let mut role = attributes
                .iter()
                .find_map(|a| match a {
                    NameAttribute::All | NameAttribute::Archive => Some(Role::Archive),
                    NameAttribute::Drafts => Some(Role::Drafts),
                    NameAttribute::Junk => Some(Role::Junk),
                    NameAttribute::Sent => Some(Role::Sent),
                    NameAttribute::Trash => Some(Role::Trash),
                    _ => None,
                })
                .unwrap_or_else(|| by_name(&title));
            if n.name().eq_ignore_ascii_case("INBOX") {
                role = Role::Inbox;
            }
            // One of each; the others are ordinary folders
            if role != Role::Other && v.iter().any(|(_, _, r)| *r == role) {
                role = Role::Other;
            }
            v.push((n.name().to_string(), title, role));
        }
        Ok(v)
    }

    /// Returns how many there are, and the server's mark for its numbers.
    pub async fn select(&mut self, name: &str) -> Result<(u32, u32), Fail> {
        self.selected = None;
        let m = within(self.s()?.select(name)).await?;
        self.selected = Some(name.into());
        Ok((m.exists, m.uid_validity.unwrap_or(1)))
    }

    pub async fn heads(&mut self, set: &str, by_uid: bool) -> Result<Vec<Arrived>, Fail> {
        let s = self.s()?;
        let got = if by_uid { all(within(s.uid_fetch(set, HEAD)).await?).await? } else { all(within(s.fetch(set, HEAD)).await?).await? };
        Ok(got
            .iter()
            .filter_map(|f| {
                Some(Arrived {
                    uid: f.uid?,
                    flags: flags(f),
                    header: f.header()?.to_vec(),
                    size: u64::from(f.size.unwrap_or(0)),
                    received: f.internal_date().map_or(0, |d| d.timestamp()),
                })
            })
            .collect())
    }

    pub async fn marks(&mut self, set: &str) -> Result<Vec<(u32, Flags)>, Fail> {
        let got = all(within(self.s()?.uid_fetch(set, "(UID FLAGS)")).await?).await?;
        Ok(got.iter().filter_map(|f| Some((f.uid?, flags(f)))).collect())
    }

    pub async fn bodies(&mut self, uids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>, Fail> {
        let got = all(within(self.s()?.uid_fetch(set(uids), "(UID BODY.PEEK[])")).await?).await?;
        Ok(got.iter().filter_map(|f| Some((f.uid?, f.body()?.to_vec()))).collect())
    }

    /// The newest first.
    pub async fn search(&mut self, what: &str) -> Result<Vec<u32>, Fail> {
        let mut v: Vec<u32> = within(self.s()?.uid_search(what)).await?.into_iter().collect();
        v.sort_unstable_by(|a, b| b.cmp(a));
        Ok(v)
    }

    pub async fn find(&mut self, message_id: &str) -> Result<Option<u32>, Fail> {
        if message_id.is_empty() || message_id.contains(['"', '\\', '\r', '\n']) || !message_id.is_ascii() {
            return Ok(None);
        }
        Ok(self.search(&format!("HEADER MESSAGE-ID \"<{message_id}>\"")).await?.first().copied())
    }

    pub async fn mark(&mut self, uid: u32, star: bool, on: bool) -> Result<(), Fail> {
        let what = format!("{}FLAGS.SILENT ({})", if on { '+' } else { '-' }, if star { "\\Flagged" } else { "\\Seen" });
        all(within(self.s()?.uid_store(uid.to_string(), what)).await?).await.map(|_| ())
    }

    pub async fn move_to(&mut self, uid: u32, folder: &str) -> Result<(), Fail> {
        if self.can_move {
            return within(self.s()?.uid_mv(uid.to_string(), folder)).await;
        }
        within(self.s()?.uid_copy(uid.to_string(), folder)).await?;
        self.delete(uid).await
    }

    /// Only this one. Without UIDPLUS it is only marked: EXPUNGE alone would
    /// take others that some other program has marked.
    pub async fn delete(&mut self, uid: u32) -> Result<(), Fail> {
        all(within(self.s()?.uid_store(uid.to_string(), "+FLAGS.SILENT (\\Deleted)")).await?).await?;
        if self.can_expunge {
            all(within(self.s()?.uid_expunge(uid.to_string())).await?).await?;
        }
        Ok(())
    }

    /// Until something happens in the selected folder, the time is up, or
    /// `asked` has something to say.
    pub async fn wait<T>(&mut self, long: Duration, asked: impl Future<Output = T>) -> Result<Wake<T>, Fail> {
        let mut asked = std::pin::pin!(asked);
        if !self.can_idle {
            return tokio::select! {
                a = &mut asked => Ok(Wake::Asked(a)),
                () = tokio::time::sleep(long.min(Duration::from_secs(60))) => {
                    within(self.s()?.noop()).await?;
                    Ok(Wake::Mail)
                }
            };
        }
        self.s()?;
        let mut idle = self.session.take().ok_or_else(away)?.idle();
        within(idle.init()).await?;
        let woken = {
            let (news, stop) = idle.wait_with_timeout(long);
            let mut news = std::pin::pin!(news);
            // The server may say "still here" now and then, which starts the
            // time in there again
            let up = tokio::time::sleep(long);
            let woken = tokio::select! {
                a = &mut asked => Ok(Wake::Asked(a)),
                () = up => Ok(Wake::Time),
                n = &mut news => match n {
                    Ok(async_imap::extensions::idle::IdleResponse::NewData(_)) => Ok(Wake::Mail),
                    Ok(async_imap::extensions::idle::IdleResponse::Timeout) => Ok(Wake::Time),
                    Ok(async_imap::extensions::idle::IdleResponse::ManualInterrupt) => Err(away()),
                    Err(e) => Err(e.into()),
                },
            };
            drop(stop);
            woken
        };
        self.session = Some(within(idle.done()).await?);
        woken
    }

    pub async fn close(mut self) {
        if let Some(s) = self.session.as_mut() {
            let _ = tokio::time::timeout(Duration::from_secs(3), s.logout()).await;
        }
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }
}

/// Gmail's "Starred" and "Important" show what is somewhere else.
fn is_virtual(a: &NameAttribute) -> bool {
    match a {
        NameAttribute::Flagged => true,
        NameAttribute::Extension(e) => e.eq_ignore_ascii_case("\\Important"),
        _ => false,
    }
}

fn flags(f: &Fetch) -> Flags {
    let mut out = Flags::default();
    for x in f.flags() {
        match x {
            Flag::Seen => out.seen = true,
            Flag::Flagged => out.starred = true,
            Flag::Answered => out.answered = true,
            _ => {}
        }
    }
    out
}

fn by_name(title: &str) -> Role {
    match title.to_lowercase().as_str() {
        "sent" | "sent items" | "sent mail" | "skickat" => Role::Sent,
        "archive" | "arkiv" => Role::Archive,
        "deleted" | "deleted items" | "trash" | "borttaget" => Role::Trash,
        "junk" | "junk email" | "junk e-mail" | "spam" | "skräppost" => Role::Junk,
        "drafts" | "utkast" => Role::Drafts,
        _ => Role::Other,
    }
}

/// "1,2,3" as short as it can be: "1:3".
pub fn set(uids: &[u32]) -> String {
    let mut v = uids.to_vec();
    v.sort_unstable();
    v.dedup();
    let mut out: Vec<String> = vec![];
    let mut i = 0;
    while i < v.len() {
        let mut j = i;
        while j + 1 < v.len() && v[j + 1] == v[j] + 1 {
            j += 1;
        }
        out.push(if i == j { v[i].to_string() } else { format!("{}:{}", v[i], v[j]) });
        i = j + 1;
    }
    out.join(",")
}

/// The letters in the names of folders (RFC 3501, 5.1.3).
fn decode_name(s: &str) -> String {
    use base64::Engine as _;
    use base64::alphabet::IMAP_MUTF7;
    use base64::engine::{GeneralPurpose, general_purpose::NO_PAD};
    let engine = GeneralPurpose::new(&IMAP_MUTF7, NO_PAD.with_decode_allow_trailing_bits(true));
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let Some(end) = rest[i..].find('-') else { break };
        let code = &rest[i + 1..i + end];
        if code.is_empty() {
            out.push('&');
        } else {
            let Ok(b) = engine.decode(code) else { return s.into() };
            let units: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            out.push_str(&String::from_utf16_lossy(&units));
        }
        rest = &rest[i + end + 1..];
    }
    crate::address::clean(&(out + rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_folders() {
        assert_eq!(decode_name("Skr&AOQ-ppost"), "Skräppost");
        assert_eq!(decode_name("A &- B"), "A & B");
        assert_eq!(decode_name("&U,BTFw-/&ZeVnLIqe-"), "台北/日本語");
        assert_eq!(decode_name("&trasig"), "&trasig");
        assert_eq!(decode_name("a&!!-b"), "a&!!-b");
    }

    #[test]
    fn sets() {
        assert_eq!(set(&[5, 1, 2, 3, 9, 2]), "1:3,5,9");
        assert_eq!(set(&[]), "");
    }

    #[test]
    fn the_token_is_sent_once() {
        let mut t = Token { email: "a@b.se", token: &"hemlig".to_string().into(), sent: false };
        assert_eq!(t.process(b""), b"user=a@b.se\x01auth=Bearer hemlig\x01\x01");
        assert!(t.process(b"{\"status\":\"400\"}").is_empty());
    }
}
