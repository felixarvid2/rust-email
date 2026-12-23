//! One connection to a mail server for reading. Always over TLS, and always
//! logged in with a token (XOAUTH2), never with a password.

use std::collections::HashMap;
use std::fmt::Debug;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use async_imap::imap_proto::{
    AttributeValue, Capability, MailboxDatum, NameAttribute, Outcome, Response, ResponseCode, Status, StatusAttribute,
};
use async_imap::{Authenticator, Client, Session};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;

use crate::provider::{Provider, Security, Server};
use crate::secrets::Secret;
use crate::store::{Arrived, Flags, Role};
use crate::tr;

const PATIENCE: Duration = Duration::from_secs(60);
/// To end a wait. A connection that has died while the computer slept should
/// not take a minute to be found out.
const SHORT: Duration = Duration::from_secs(10);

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

fn short(s: &str) -> String {
    crate::address::clean(s).chars().take(200).collect()
}

impl From<async_imap::error::Error> for Fail {
    fn from(e: async_imap::error::Error) -> Self {
        use async_imap::error::Error;
        match e {
            Error::No(s) | Error::Bad(s) => Self::No(short(&s)),
            Error::Validate(e) => Self::No(e.to_string()),
            _ => away(),
        }
    }
}

async fn within<T, E: Into<Fail>>(f: impl Future<Output = Result<T, E>>) -> Result<T, Fail> {
    within_time(PATIENCE, f).await
}

async fn within_time<T, E: Into<Fail>>(long: Duration, f: impl Future<Output = Result<T, E>>) -> Result<T, Fail> {
    match tokio::time::timeout(long, f).await {
        Ok(r) => r.map_err(Into::into),
        Err(_) => Err(away()),
    }
}

/// For as long as something comes. A large message on a slow line can take
/// many minutes, and is not to be begun with again and again.
async fn while_it_comes<T>(come: &AtomicU64, patience: Duration, f: impl Future<Output = T>) -> Result<T, Fail> {
    let mut f = std::pin::pin!(f);
    let mut last = come.load(Ordering::Relaxed);
    loop {
        tokio::select! {
            r = &mut f => return Ok(r),
            () = tokio::time::sleep(patience) => {
                let now = come.load(Ordering::Relaxed);
                if now == last {
                    return Err(away());
                }
                last = now;
            }
        }
    }
}

/// Counts what comes.
#[derive(Debug)]
struct Counted {
    inner: Wire,
    come: Arc<AtomicU64>,
}

impl AsyncRead for Counted {
    fn poll_read(mut self: Pin<&mut Self>, c: &mut Context<'_>, b: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = b.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(c, b);
        self.come.fetch_add((b.filled().len() - before) as u64, Ordering::Relaxed);
        r
    }
}

impl AsyncWrite for Counted {
    fn poll_write(mut self: Pin<&mut Self>, c: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(c, b)
    }

    fn poll_flush(mut self: Pin<&mut Self>, c: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(c)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, c: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(c)
    }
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
    session: Session<Counted>,
    come: Arc<AtomicU64>,
    can_move: bool,
    can_idle: bool,
    can_expunge: bool,
    selected: Option<Selected>,
    /// What each folder had when it was last looked through.
    seen: HashMap<String, (u32, u32)>,
    /// The server has told of something that has not been looked at.
    news: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Selected {
    pub name: String,
    pub exists: u32,
    /// The server's mark for its numbers: with another, they are others.
    pub validity: u32,
    next: u32,
}

/// How a wait ended.
#[derive(Debug, PartialEq)]
pub enum Wake<T> {
    Mail,
    Time,
    Asked(T),
}

/// The words of a no, with those that help to tell what kind it is.
fn no(o: &Outcome) -> Fail {
    let words = o.information.as_deref().unwrap_or("no");
    Fail::No(short(&match &o.code {
        Some(ResponseCode::BadCharset(_)) => format!("BADCHARSET {words}"),
        _ => words.to_string(),
    }))
}

impl Conn {
    pub async fn open(server: &Server, email: &str, token: &Secret) -> Result<Self, Fail> {
        let come = Arc::new(AtomicU64::new(0));
        let mut client = Client::new(Counted { inner: wire(server).await?, come: come.clone() });
        within(async { client.read_response().await.map_err(|_| away())?.ok_or_else(away) }).await?;
        let session = tokio::time::timeout(PATIENCE, client.authenticate("XOAUTH2", Token { email, token, sent: false }))
            .await
            .map_err(|_| away())?;
        let session = session.map_err(|(e, _)| match Fail::from(e) {
            // There is nothing wrong with the login, and asking the user to
            // do it again would be of no use
            Fail::No(s) if is_passing(&s) => Fail::Net(s),
            Fail::No(s) => Fail::Login(s),
            f => f,
        })?;
        let mut c =
            Self { session, come, can_move: false, can_idle: false, can_expunge: false, selected: None, seen: HashMap::new(), news: false };
        let caps: Vec<String> = c
            .ask("CAPABILITY", |r| match r {
                Response::Capabilities(v) => Some(
                    v.iter()
                        .filter_map(|c| match c {
                            Capability::Atom(a) => Some(a.to_uppercase()),
                            _ => None,
                        })
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .await?
            .concat();
        let has = |c: &str| caps.iter().any(|k| k == c);
        (c.can_move, c.can_idle, c.can_expunge) = (has("MOVE"), has("IDLE"), has("UIDPLUS"));
        Ok(c)
    }

    /// One command, and what the server has to say about it, up to its answer
    /// to just this. Nothing else is an answer: a no, or a connection that
    /// ends in the middle, must never look like there was nothing there.
    async fn ask<T>(&mut self, command: &str, take: impl FnMut(&Response) -> Option<T>) -> Result<Vec<T>, Fail> {
        self.ask_in_parts(&[command.to_string()], take).await
    }

    /// After each part but the last, the server says when it wants the next.
    async fn ask_in_parts<T>(&mut self, parts: &[String], mut take: impl FnMut(&Response) -> Option<T>) -> Result<Vec<T>, Fail> {
        let (first, rest) = parts.split_first().ok_or_else(|| Fail::Here("imap".into()))?;
        let id = within(self.session.run_command(first)).await?;
        let (mut rest, mut patience) = (rest.iter(), PATIENCE);
        let mut v = vec![];
        loop {
            let r = while_it_comes(&self.come, patience, self.session.read_response()).await?;
            let r = r.map_err(|_| away())?.ok_or_else(away)?;
            match r.parsed() {
                Response::Done { tag, status, outcome } if *tag == id => {
                    return match status {
                        Status::Ok => Ok(v),
                        Status::No | Status::Bad => Err(no(outcome)),
                        _ => Err(away()),
                    };
                }
                Response::Continue(_) => {
                    let next = rest.next().ok_or_else(away)?;
                    // One with files takes its time to send, on a slow line
                    patience = PATIENCE + Duration::from_secs(next.len() as u64 / 20_000);
                    within_time(patience, self.session.run_command_untagged(next)).await?;
                }
                r => {
                    self.news |= is_news(r);
                    v.extend(take(r));
                }
            }
        }
    }

    async fn tell(&mut self, command: &str) -> Result<(), Fail> {
        self.ask(command, |_| None::<()>).await.map(|_| ())
    }

    /// Whether something has come to the folder that is waited on, that has
    /// not been looked at.
    pub fn has_news(&self) -> bool {
        self.news
    }

    /// (name, title, role)
    pub async fn folders(&mut self, provider: Provider) -> Result<Vec<(String, String, Role)>, Fail> {
        type Found = (String, Option<String>, Vec<NameAttribute<'static>>);
        let names: Vec<Found> = self
            .ask("LIST \"\" \"*\"", |r| match r {
                Response::MailboxData(MailboxDatum::List(l)) => Some((
                    l.name.to_string(),
                    l.delimiter.as_ref().map(ToString::to_string),
                    l.name_attributes.iter().map(|a| a.clone().into_owned()).collect(),
                )),
                _ => None,
            })
            .await?;
        // Every account has one. Without it the answer is not to be believed,
        // and what is here is not to be thrown away for its sake.
        if !names.iter().any(|(n, ..)| n.eq_ignore_ascii_case("INBOX")) {
            return Err(Fail::No(tr("Servern visade inga mappar.", "The server showed no folders.").into()));
        }
        Ok(roles(names, provider))
    }

    pub async fn make_folder(&mut self, title: &str) -> Result<(), Fail> {
        let name = quoted(&encode_name(title))?;
        self.tell(&format!("CREATE {name}")).await?;
        // Some programs show only those that are followed
        match self.tell(&format!("SUBSCRIBE {name}")).await {
            Err(Fail::No(_)) => Ok(()),
            r => r,
        }
    }

    /// Returns how many there are, and the server's mark for its numbers.
    pub async fn select(&mut self, name: &str) -> Result<(u32, u32), Fail> {
        // What comes from here on is about another folder
        self.selected = None;
        let news = self.news;
        enum Is {
            Exists(u32),
            Validity(u32),
            Next(u32),
        }
        let said = self
            .ask(&format!("SELECT {}", quoted(name)?), |r| match r {
                Response::MailboxData(MailboxDatum::Exists(n)) => Some(Is::Exists(*n)),
                Response::Data { status: Status::Ok, outcome } => match outcome.code {
                    Some(ResponseCode::UidValidity(n)) => Some(Is::Validity(n)),
                    Some(ResponseCode::UidNext(n)) => Some(Is::Next(n)),
                    _ => None,
                },
                _ => None,
            })
            .await?;
        self.news = news;
        let last = |f: fn(&Is) -> Option<u32>| said.iter().rev().find_map(f);
        let exists = last(|i| if let Is::Exists(n) = i { Some(*n) } else { None });
        let validity = last(|i| if let Is::Validity(n) = i { Some(*n) } else { None });
        let next = last(|i| if let Is::Next(n) = i { Some(*n) } else { None }).unwrap_or(0);
        let (Some(exists), Some(validity)) = (exists, validity) else {
            return Err(Fail::No(format!("{name}: SELECT")));
        };
        if name.eq_ignore_ascii_case("INBOX") && self.seen.get(name).is_some_and(|s| *s != (exists, next)) {
            self.news = true;
        }
        self.selected = Some(Selected { name: name.into(), exists, validity, next });
        Ok((exists, validity))
    }

    /// The selected folder is about to be looked through: what comes from
    /// here on is news.
    pub fn looks(&mut self) {
        if let Some(s) = &self.selected {
            self.seen.insert(s.name.clone(), (s.exists, s.next));
        }
        self.news = false;
    }

    /// Something that changes when a folder does, without selecting it.
    pub async fn status(&mut self, name: &str) -> Result<Vec<u32>, Fail> {
        let v = self
            .ask(&format!("STATUS {} (MESSAGES UIDNEXT UNSEEN)", quoted(name)?), |r| match r {
                Response::MailboxData(MailboxDatum::Status { status, .. }) => Some(
                    status
                        .iter()
                        .filter_map(|s| match s {
                            StatusAttribute::Messages(n) | StatusAttribute::UidNext(n) | StatusAttribute::Unseen(n) => Some(*n),
                            _ => None,
                        })
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .await?;
        Ok(v.concat())
    }

    pub async fn heads(&mut self, set: &str, by_uid: bool) -> Result<Vec<Arrived>, Fail> {
        let uid = if by_uid { "UID " } else { "" };
        self.ask(&format!("{uid}FETCH {set} {HEAD}"), |r| {
            let Response::Fetch(_, a) = r else { return None };
            Some(Arrived {
                uid: uid_of(a)?,
                flags: flags(a)?,
                draft: is_draft(a),
                header: a.iter().find_map(|x| match x {
                    AttributeValue::BodySection { section: Some(_), data, .. } => Some(data.as_deref().unwrap_or_default().to_vec()),
                    _ => None,
                })?,
                size: a.iter().find_map(|x| if let AttributeValue::Rfc822Size(n) = x { Some(u64::from(*n)) } else { None }).unwrap_or(0),
                received: a
                    .iter()
                    .find_map(|x| if let AttributeValue::InternalDate(d) = x { crate::when::from_imap(d) } else { None })
                    .unwrap_or(0),
            })
        })
        .await
    }

    /// The last says whether it is being written.
    pub async fn marks(&mut self, set: &str) -> Result<Vec<(u32, Flags, bool)>, Fail> {
        self.ask(&format!("UID FETCH {set} (UID FLAGS)"), |r| match r {
            Response::Fetch(_, a) => Some((uid_of(a)?, flags(a)?, is_draft(a))),
            _ => None,
        })
        .await
    }

    pub async fn bodies(&mut self, uids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>, Fail> {
        self.ask(&format!("UID FETCH {} (UID BODY.PEEK[])", set(uids)), |r| {
            let Response::Fetch(_, a) = r else { return None };
            let raw = a.iter().find_map(|x| match x {
                AttributeValue::BodySection { section: None, data: Some(d), .. } => Some(d.to_vec()),
                _ => None,
            })?;
            Some((uid_of(a)?, raw))
        })
        .await
    }

    /// The newest first. `what`: apart where there are letters that are not
    /// ASCII, which the server takes in pieces.
    pub async fn search(&mut self, what: &[String]) -> Result<Vec<u32>, Fail> {
        let mut parts = what.to_vec();
        let charset = if parts.len() > 1 { "CHARSET UTF-8 " } else { "" };
        parts.first_mut().ok_or_else(|| Fail::Here("search".into()))?.insert_str(0, &format!("UID SEARCH {charset}"));
        let found =
            self.ask_in_parts(&parts, |r| if let Response::MailboxData(MailboxDatum::Search(v)) = r { Some(v.clone()) } else { None });
        let mut v = found.await?.concat();
        v.sort_unstable_by(|a, b| b.cmp(a));
        v.dedup();
        Ok(v)
    }

    pub async fn find(&mut self, message_id: &str) -> Result<Option<u32>, Fail> {
        if message_id.is_empty() || message_id.contains(['"', '\\', '\r', '\n']) || !message_id.is_ascii() {
            return Ok(None);
        }
        Ok(self.search(&[format!("HEADER MESSAGE-ID \"<{message_id}>\"")]).await?.first().copied())
    }

    /// Puts one among the drafts. Gives its number, if the server has kept its
    /// name so that it can be found again.
    pub async fn put_draft(&mut self, folder: &str, raw: &[u8], message_id: &str) -> Result<Option<u32>, Fail> {
        let raw = std::str::from_utf8(raw).map_err(|e| Fail::Here(e.to_string()))?;
        let first = format!("APPEND {} (\\Draft \\Seen) {{{}}}", quoted(folder)?, raw.len());
        self.select(folder).await?;
        let next = self.selected.as_ref().map_or(0, |s| s.next);
        self.ask_in_parts(&[first, raw.into()], |_| None::<()>).await?;
        self.select(folder).await?;
        let uid = self.find(message_id).await?;
        if uid.is_none() && next > 0 {
            // It is not to be left there, when the next one would not take
            // its place
            let mut new = self.search(&[format!("UID {next}:*")]).await?;
            new.retain(|u| *u >= next);
            if let [one] = new[..] {
                self.delete(&one.to_string()).await?;
            }
        }
        Ok(uid)
    }

    /// `uids`: one, or a set of them.
    pub async fn mark(&mut self, uids: &str, star: bool, on: bool) -> Result<(), Fail> {
        let (sign, flag) = (if on { '+' } else { '-' }, if star { "\\Flagged" } else { "\\Seen" });
        self.tell(&format!("UID STORE {uids} {sign}FLAGS.SILENT ({flag})")).await
    }

    pub async fn move_to(&mut self, uids: &str, folder: &str) -> Result<(), Fail> {
        let folder = quoted(folder)?;
        if self.can_move {
            return self.tell(&format!("UID MOVE {uids} {folder}")).await;
        }
        self.tell(&format!("UID COPY {uids} {folder}")).await?;
        self.delete(uids).await
    }

    /// Only these. Without UIDPLUS it is only marked: EXPUNGE alone would
    /// take others that some other program has marked.
    pub async fn delete(&mut self, uids: &str) -> Result<(), Fail> {
        self.tell(&format!("UID STORE {uids} +FLAGS.SILENT (\\Deleted)")).await?;
        if self.can_expunge {
            self.tell(&format!("UID EXPUNGE {uids}")).await?;
        }
        Ok(())
    }

    /// Until something happens in the selected folder, the time is up, or
    /// `asked` has something to say. That is given back with a failure too,
    /// so that it is not forgotten.
    pub async fn wait<T>(&mut self, long: Duration, asked: impl Future<Output = T>) -> Result<Wake<T>, (Fail, Option<T>)> {
        let mut asked = std::pin::pin!(asked);
        if !self.can_idle {
            return tokio::select! {
                a = &mut asked => Ok(Wake::Asked(a)),
                () = tokio::time::sleep(long.min(Duration::from_secs(60))) => {
                    self.tell("NOOP").await.map_err(|f| (f, None))?;
                    Ok(Wake::Mail)
                }
            };
        }
        let id = within(self.session.run_command("IDLE")).await.map_err(|f| (f, None))?;
        loop {
            let said = self.next(PATIENCE, |r| match r {
                Response::Continue(_) => Err(true),
                Response::Done { tag, .. } if *tag == id => Err(false),
                r => Ok(is_news(r)),
            });
            match said.await.map_err(|f| (f, None))? {
                Ok(news) => self.news |= news,
                Err(true) => break,
                Err(false) => {
                    // It says that it can, but will not
                    self.can_idle = false;
                    return Ok(Wake::Mail);
                }
            }
        }
        let woken = if self.news {
            Ok(Wake::Mail)
        } else {
            tokio::select! {
                a = &mut asked => Ok(Wake::Asked(a)),
                () = tokio::time::sleep(long) => Ok(Wake::Time),
                r = until_news(&mut self.session) => r.map(|()| Wake::Mail),
            }
        };
        let done = match &woken {
            Ok(_) => self.end_idle(&id).await,
            Err(_) => Ok(()),
        };
        match (woken, done) {
            (Ok(w), Ok(())) => {
                self.news |= matches!(w, Wake::Mail);
                Ok(w)
            }
            (Ok(Wake::Asked(a)), Err(f)) => Err((f, Some(a))),
            (Err(f), _) | (_, Err(f)) => Err((f, None)),
        }
    }

    async fn end_idle(&mut self, id: &async_imap::imap_proto::RequestId) -> Result<(), Fail> {
        tokio::time::timeout(SHORT, self.session.run_command_untagged("DONE")).await.map_err(|_| away())??;
        loop {
            let said = self.next(SHORT, |r| match r {
                Response::Done { tag, .. } if tag == id => None,
                r => Some(is_news(r)),
            });
            match said.await? {
                Some(news) => self.news |= news,
                None => return Ok(()),
            }
        }
    }

    async fn next<T>(&mut self, patience: Duration, f: impl FnOnce(&Response) -> T) -> Result<T, Fail> {
        let r = while_it_comes(&self.come, patience, self.session.read_response()).await?;
        Ok(f(r.map_err(|_| away())?.ok_or_else(away)?.parsed()))
    }

    pub async fn close(mut self) {
        let _ = tokio::time::timeout(Duration::from_secs(3), self.session.logout()).await;
    }

    pub fn selected(&self) -> Option<&Selected> {
        self.selected.as_ref()
    }
}

async fn until_news(s: &mut Session<Counted>) -> Result<(), Fail> {
    loop {
        let r = s.read_response().await.map_err(|_| away())?.ok_or_else(away)?;
        if is_news(r.parsed()) || matches!(r.parsed(), Response::Fetch(..)) {
            return Ok(());
        }
    }
}

fn is_news(r: &Response) -> bool {
    matches!(r, Response::MailboxData(MailboxDatum::Exists(_)) | Response::Expunge(_) | Response::Vanished { .. })
}

/// A no to the login that is not about the login.
fn is_passing(words: &str) -> bool {
    let w = words.to_lowercase();
    ["simultaneous", "too many", "unavailable", "in use", "inuse", "throttl", "try again", "temporar", "server error", "not connected"]
        .iter()
        .any(|p| w.contains(p))
}

/// A name for a command. What it has in it was said by the server.
fn quoted(name: &str) -> Result<String, Fail> {
    if name.contains(['\r', '\n', '\0']) {
        return Err(Fail::No(short(name)));
    }
    Ok(format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// What each folder is for. First what the server says, and only for what is
/// still missing by the names: a label of one's own at Gmail can be called
/// "Archive" too.
fn roles(names: Vec<(String, Option<String>, Vec<NameAttribute<'static>>)>, provider: Provider) -> Vec<(String, String, Role)> {
    let mut v: Vec<(String, String, Role)> = vec![];
    let mut taken = vec![Role::Inbox];
    for (name, delimiter, attributes) in names {
        if attributes.iter().any(|a| matches!(a, NameAttribute::NoSelect) || is_virtual(a)) {
            continue;
        }
        let title = decode_name(&name);
        let title = delimiter.filter(|d| !d.is_empty()).map_or(title.clone(), |d| {
            title
                .strip_prefix("[Gmail]")
                .or(title.strip_prefix("[Google Mail]"))
                .unwrap_or(&title)
                .trim_start_matches(d.as_str())
                .replace(d.as_str(), " / ")
        });
        let said = attributes.iter().find_map(|a| match a {
            NameAttribute::All | NameAttribute::Archive => Some(Role::Archive),
            NameAttribute::Drafts => Some(Role::Drafts),
            NameAttribute::Junk => Some(Role::Junk),
            NameAttribute::Sent => Some(Role::Sent),
            NameAttribute::Trash => Some(Role::Trash),
            _ => None,
        });
        // One of each; the others are ordinary folders
        let role =
            if name.eq_ignore_ascii_case("INBOX") { Role::Inbox } else { said.filter(|r| !taken.contains(r)).unwrap_or(Role::Other) };
        taken.push(role);
        v.push((name, title, role));
    }
    if provider != Provider::Google {
        for (_, title, role) in v.iter_mut().filter(|(_, _, r)| *r == Role::Other) {
            let by = by_name(title);
            if by != Role::Other && !taken.contains(&by) {
                *role = by;
                taken.push(by);
            }
        }
    }
    v
}

/// Gmail's "Starred" and "Important" show what is somewhere else.
fn is_virtual(a: &NameAttribute) -> bool {
    match a {
        NameAttribute::Flagged => true,
        NameAttribute::Extension(e) => e.eq_ignore_ascii_case("\\Important"),
        _ => false,
    }
}

fn uid_of(a: &[AttributeValue]) -> Option<u32> {
    a.iter().find_map(|x| if let AttributeValue::Uid(n) = x { Some(*n) } else { None })
}

fn flags(a: &[AttributeValue]) -> Option<Flags> {
    let f = a.iter().find_map(|x| if let AttributeValue::Flags(f) = x { Some(f) } else { None })?;
    let has = |n: &str| f.iter().any(|x| x.eq_ignore_ascii_case(n));
    Some(Flags { seen: has("\\Seen"), starred: has("\\Flagged"), answered: has("\\Answered") })
}

fn is_draft(a: &[AttributeValue]) -> bool {
    a.iter().any(|x| matches!(x, AttributeValue::Flags(f) if f.iter().any(|x| x.eq_ignore_ascii_case("\\Draft"))))
}

fn by_name(title: &str) -> Role {
    match title.to_lowercase().as_str() {
        "sent" | "sent items" | "sent mail" | "skickat" => Role::Sent,
        "archive" | "arkiv" | "archiv" | "archives" => Role::Archive,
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
            let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
            out.push_str(&String::from_utf16_lossy(&units));
        }
        rest = &rest[i + end + 1..];
    }
    crate::address::clean(&(out + rest))
}

fn encode_name(s: &str) -> String {
    use base64::Engine as _;
    use base64::alphabet::IMAP_MUTF7;
    use base64::engine::{GeneralPurpose, general_purpose::NO_PAD};
    let engine = GeneralPurpose::new(&IMAP_MUTF7, NO_PAD);
    let (mut out, mut units) = (String::new(), vec![]);
    let end = |units: &mut Vec<u8>, out: &mut String| {
        if !units.is_empty() {
            out.push_str(&format!("&{}-", engine.encode(std::mem::take(units))));
        }
    };
    for c in s.chars() {
        if matches!(c, ' '..='~') {
            end(&mut units, &mut out);
            out.push(c);
            if c == '&' {
                out.push('-');
            }
        } else {
            units.extend(c.encode_utf16(&mut [0; 2]).iter().flat_map(|u| u.to_be_bytes()));
        }
    }
    end(&mut units, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_folders() {
        assert_eq!(decode_name("Skr&AOQ-ppost"), "Skräppost");
        assert_eq!(decode_name("A &- B"), "A & B");
        assert_eq!(decode_name("&U,BTFw-/&ZeVnLIqe-"), "台北/日本語");
        for s in ["Skräppost", "A & B", "台北/日本語", "Räkningar & kvitton 🎉", ""] {
            assert_eq!(decode_name(&encode_name(s)), s);
        }
        assert_eq!(encode_name("Skräppost & Co"), "Skr&AOQ-ppost &- Co");
        assert_eq!(decode_name("&trasig"), "&trasig");
        assert_eq!(decode_name("a&!!-b"), "a&!!-b");
    }

    #[test]
    fn what_folders_are_for() {
        let f = |n: &str, a: Option<NameAttribute<'static>>| (n.to_string(), Some("/".to_string()), a.into_iter().collect());
        // Labels of one's own come before those that Gmail has
        let all = vec![
            f("Archive", None),
            f("Trash", None),
            f("INBOX", None),
            f("[Gmail]", Some(NameAttribute::NoSelect)),
            f("[Gmail]/All Mail", Some(NameAttribute::All)),
            f("[Gmail]/Starred", Some(NameAttribute::Flagged)),
            f("[Gmail]/Trash", Some(NameAttribute::Trash)),
            f("Jobb/Kvitton", None),
        ];
        let v = roles(all, Provider::Google);
        let v: Vec<(&str, Role)> = v.iter().map(|(_, t, r)| (t.as_str(), *r)).collect();
        assert_eq!(
            v,
            [
                ("Archive", Role::Other),
                ("Trash", Role::Other),
                ("INBOX", Role::Inbox),
                ("All Mail", Role::Archive),
                ("Trash", Role::Trash),
                ("Jobb / Kvitton", Role::Other)
            ]
        );
        let v = roles(
            vec![f("Archive", None), f("Deleted", None), f("Sent", Some(NameAttribute::Sent)), f("Skickat", None)],
            Provider::Microsoft,
        );
        assert_eq!(v.iter().map(|(.., r)| *r).collect::<Vec<_>>(), [Role::Archive, Role::Trash, Role::Sent, Role::Other]);
        assert!(quoted("a\r\nb").is_err() && quoted("a\"b\\").unwrap() == "\"a\\\"b\\\\\"");
        assert!(is_passing("[ALERT] Too many simultaneous connections. (Failure)") && !is_passing("Invalid credentials (Failure)"));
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
