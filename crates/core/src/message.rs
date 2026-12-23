//! What is in a message: who, when and what, its words and its files.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use mail_parser::{Address as Parsed, MessageParser, MimeHeaders, PartType};
use serde::{Deserialize, Serialize};

use crate::address::{Address, clean};
use crate::calendar::{self, Invitation};
use crate::html::{self, Block, Page, Source};
use crate::safely::safely;
use crate::{links, tr};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Category {
    /// From people.
    #[default]
    Main,
    /// Receipts, alarms, codes and the like.
    Notice,
    News,
}

impl Category {
    pub const ALL: [Self; 3] = [Self::Main, Self::Notice, Self::News];

    pub fn number(self) -> i64 {
        self as i64
    }

    pub fn from_number(n: i64) -> Self {
        Self::ALL.into_iter().find(|c| c.number() == n).unwrap_or_default()
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::Main => tr("Viktigt", "Important"),
            Self::Notice => tr("Notiser", "Notices"),
            Self::News => tr("Nyhetsbrev", "Newsletters"),
        }
    }
}

/// What the user's own mail server found when the message came.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Auth {
    /// The sender's domain vouches for it.
    Pass,
    /// It says that it comes from a domain that does not know of it.
    Fail,
    /// The server that sent it may not send for that domain. It can also have
    /// been sent on by somebody.
    Doubt,
    /// Somebody else vouches for it, but not the domain that it says.
    Unproven,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unsubscribe {
    /// Done by asking the sender's server (RFC 8058).
    pub one_click: Option<String>,
    /// Done by sending a message: a mailto address.
    pub mail: Option<String>,
    /// Done by the user on a page.
    pub web: Option<String>,
}

impl Unsubscribe {
    pub fn any(&self) -> bool {
        self.one_click.is_some() || self.mail.is_some() || self.web.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Head {
    pub message_id: String,
    /// The messages that this one follows, the oldest first.
    pub refs: Vec<String>,
    pub subject: String,
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub reply_to: Vec<Address>,
    pub date: i64,
    pub unsubscribe: Unsubscribe,
    pub auth: Auth,
    pub category: Category,
    /// Judged by the kind of message, before all of it has come.
    pub attachments: bool,
    /// Sent by a machine, such as one that tells that somebody is away.
    pub auto: bool,
}

impl Head {
    pub fn title(&self) -> &str {
        if self.subject.trim().is_empty() { tr("(inget ämne)", "(no subject)") } else { &self.subject }
    }
}

/// For all the text in a message.
const MAX_TIME: Duration = Duration::from_millis(1000);
const MAX_PARTS: usize = 60;

fn people(a: Option<&Parsed>) -> Vec<Address> {
    a.map_or_else(Vec::new, |a| {
        a.iter()
            .take(500)
            .filter(|a| a.address.is_some())
            .map(|a| Address::new(a.name().unwrap_or_default(), a.address().unwrap_or_default()))
            .collect()
    })
}

fn id(s: &str) -> String {
    s.trim().trim_matches(['<', '>']).chars().filter(|c| !c.is_whitespace() && !c.is_control()).take(500).collect()
}

/// To whom a draft goes: openly, as a copy and in secret. Every one, also
/// what is no address yet, so that nobody goes missing without a word.
pub fn addressed(raw: &[u8]) -> [String; 3] {
    let Some(m) = MessageParser::default().parse_headers(raw) else { return Default::default() };
    [m.to(), m.cc(), m.bcc()].map(|a| {
        let all = a.into_iter().flat_map(Parsed::iter).filter_map(|a| match (a.name(), a.address()) {
            (name, Some(email)) => Some(Address::new(name.unwrap_or_default(), email).full()),
            (Some(name), None) => Some(clean(name)),
            (None, None) => None,
        });
        all.filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(", ")
    })
}

/// From the first lines, or all, of a message.
pub fn head(raw: &[u8]) -> Head {
    safely(|| read_head(raw)).unwrap_or_default()
}

fn read_head(raw: &[u8]) -> Head {
    let Some(m) = MessageParser::default().parse_headers(raw) else { return Head::default() };
    let raw_headers: Vec<(String, String)> =
        m.headers_raw().map(|(k, v)| (k.to_ascii_lowercase(), v.replace(['\r', '\n', '\t'], " ").trim().to_string())).collect();
    let get = |name: &str| raw_headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let list = |v: &mail_parser::HeaderValue| -> Vec<String> {
        match (v.as_text_list(), v.as_text()) {
            (Some(l), _) => l.iter().map(|s| id(s)).collect(),
            (_, Some(s)) => vec![id(s)],
            _ => vec![],
        }
    };
    let mut refs: Vec<String> = list(m.references());
    for r in list(m.in_reply_to()) {
        if !refs.contains(&r) {
            refs.push(r);
        }
    }
    refs.retain(|r| !r.is_empty());
    if refs.len() > 60 {
        refs.drain(1..refs.len() - 59);
    }
    let senders = people(m.from());
    // Which of them that is shown differs between programs
    let several = senders.len() > 1 || raw_headers.iter().filter(|(k, _)| k == "from").count() > 1;
    let from = senders.into_iter().next().or_else(|| people(m.sender()).into_iter().next()).unwrap_or_default();
    let unsubscribe = unsubscribe(get("list-unsubscribe"), get("list-unsubscribe-post"));
    let kind = get("content-type").unwrap_or_default().to_lowercase();
    Head {
        message_id: id(m.message_id().unwrap_or_default()),
        refs,
        subject: clean(m.subject().unwrap_or_default()).trim().chars().take(500).collect(),
        category: category(&from, unsubscribe.any(), &get),
        auth: if several { Auth::Fail } else { auth(&raw_headers, from.domain()) },
        from,
        to: people(m.to()),
        cc: people(m.cc()),
        reply_to: people(m.reply_to()),
        date: m.date().map_or(0, mail_parser::DateTime::to_timestamp),
        unsubscribe,
        attachments: kind.starts_with("multipart/mixed")
            || (!kind.is_empty() && !kind.starts_with("multipart/") && !kind.starts_with("text/")),
        auto: get("auto-submitted").is_some_and(|v| !v.trim().eq_ignore_ascii_case("no")),
    }
}

/// Only what the user's own server says counts, and it writes at the top.
/// What is further down may have come with the message.
fn auth(headers: &[(String, String)], from: &str) -> Auth {
    let Some((_, v)) = headers.iter().find(|(k, _)| k == "authentication-results") else { return Auth::Unknown };
    let v = bare(&v.to_lowercase());
    let first = v.split(';').next().unwrap_or_default().trim();
    // Outlook.com leaves its name out and begins with the first result
    let ours = first == "mx.google.com" || first.split(' ').next().is_some_and(|f| f.ends_with(".outlook.com") || f.starts_with("spf="));
    if !ours {
        return Auth::Unknown;
    }
    // Each with what it was that passed: ("spf", "pass", "mail.example.com")
    let results: Vec<(&str, &str, &str)> = v
        .split(';')
        .filter_map(|p| {
            let mut words = p.split_whitespace();
            let (what, result) = words.next()?.split_once('=')?;
            let of = |keys: [&str; 2]| {
                keys.iter().find_map(|k| words.clone().find_map(|w| w.strip_prefix(k)?.strip_prefix('='))).unwrap_or_default()
            };
            let domain = match what {
                "dmarc" => of(["header.from", "header.from"]),
                "dkim" => of(["header.d", "header.i"]),
                "spf" => of(["smtp.mailfrom", "smtp.helo"]),
                _ => return None,
            };
            Some((what, result, domain.rsplit('@').next().unwrap_or_default()))
        })
        .collect();
    let mut dmarc = results.iter().filter(|(w, ..)| *w == "dmarc");
    if let Some((_, result, domain)) = dmarc.next() {
        // More than one is one more than the server writes
        if dmarc.next().is_some() {
            return Auth::Doubt;
        }
        match *result {
            "pass" | "bestguesspass" if domain.is_empty() || links::same_owner(domain, from) => return Auth::Pass,
            "pass" | "bestguesspass" | "fail" => return Auth::Fail,
            _ => {}
        }
    }
    // The domain says nothing about who may send. What else is there?
    if results.iter().any(|(w, r, d)| *w != "dmarc" && *r == "pass" && links::same_owner(d, from)) {
        Auth::Pass
    } else if results.iter().any(|(w, r, _)| *w == "spf" && matches!(*r, "fail" | "softfail")) {
        Auth::Doubt
    } else if results.is_empty() {
        Auth::Unknown
    } else {
        Auth::Unproven
    }
}

/// Without quotes and comments: what is in them can be the sender's words.
fn bare(v: &str) -> String {
    let (mut out, mut quoted, mut deep, mut skip) = (String::new(), false, 0, false);
    for c in v.chars() {
        match c {
            _ if skip => skip = false,
            '\\' if quoted || deep > 0 => skip = true,
            '"' if deep == 0 => quoted = !quoted,
            '(' if !quoted => deep += 1,
            ')' if !quoted && deep > 0 => {
                deep -= 1;
                out.push(' ');
            }
            c if !quoted && deep == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

fn unsubscribe(v: Option<&str>, post: Option<&str>) -> Unsubscribe {
    let mut u = Unsubscribe::default();
    let Some(v) = v else { return u };
    let one = post.is_some_and(|p| p.replace(' ', "").eq_ignore_ascii_case("List-Unsubscribe=One-Click"));
    for part in v.split('<').skip(1).filter_map(|p| p.split('>').next()).take(6) {
        let part: String = part.split_whitespace().collect();
        let Some(url) = links::allowed(&part) else { continue };
        match url.scheme() {
            "mailto" => u.mail = u.mail.or(Some(url.into())),
            "https" if one => u.one_click = u.one_click.or(Some(url.into())),
            _ => u.web = u.web.or(Some(url.into())),
        }
    }
    u
}

fn category<'a>(from: &Address, list: bool, get: &impl Fn(&str) -> Option<&'a str>) -> Category {
    const NOTICE: [&str; 38] = [
        "alert",
        "alerts",
        "account",
        "accounts",
        "auto-confirm",
        "billing",
        "bokning",
        "booking",
        "calendar-notification",
        "confirm",
        "delivery",
        "faktura",
        "invoice",
        "kvitto",
        "notification",
        "notifications",
        "notify",
        "notiser",
        "order",
        "orders",
        "payment",
        "payments",
        "receipt",
        "receipts",
        "security",
        "security-noreply",
        "service",
        "shipping",
        "sparning",
        "status",
        "ticket",
        "tickets",
        "verification",
        "verify",
        "account-security-noreply",
        "drive-shares-noreply",
        "orderbekraftelse",
        "no-reply-aws",
    ];
    let local = from.email.split('@').next().unwrap_or_default().to_lowercase();
    let base = local.split('+').next().unwrap_or_default();
    if NOTICE.contains(&base) {
        return Category::Notice;
    }
    if list || get("list-id").is_some() || get("precedence").is_some_and(|p| p.eq_ignore_ascii_case("bulk")) {
        // A list where people talk is not a newsletter
        return if get("list-post").is_some_and(|p| p.to_lowercase().contains("mailto:")) { Category::Main } else { Category::News };
    }
    let no_reply = ["noreply", "no-reply", "no_reply", "donotreply", "do-not-reply", "svara-ej", "ej-svar", "mailer-daemon"];
    if no_reply.iter().any(|n| base.contains(n)) || get("auto-submitted").is_some_and(|a| a.to_lowercase().starts_with("auto-generated")) {
        return Category::Notice;
    }
    Category::Main
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub index: usize,
    pub name: String,
    pub mime: String,
    pub size: u64,
    /// Shown in the text, and so not among the files.
    pub inline: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Body {
    pub page: Page,
    pub attachments: Vec<Attachment>,
    /// The pictures in the text, by their names there.
    pub pictures: Vec<(String, Vec<u8>)>,
    pub has_html: bool,
    /// Encrypted by the sender with PGP or S/MIME, which Kuvert cannot open.
    pub encrypted: bool,
    pub invitation: Option<Invitation>,
    /// Kuvert stumbled over it. What the page says is not from the sender.
    pub broken: bool,
}

pub fn body(raw: &[u8]) -> Body {
    safely(|| read_body(raw)).unwrap_or_else(|| Body {
        page: html::from_text(tr("Kuvert klarar inte att läsa det här mejlet.", "Kuvert is not able to read this message.")),
        broken: true,
        ..Body::default()
    })
}

fn read_body(raw: &[u8]) -> Body {
    let Some(m) = MessageParser::default().parse(raw) else { return Body::default() };
    let mut b = Body::default();
    let end = Instant::now() + MAX_TIME;
    b.invitation = m.parts.iter().filter(|p| p.is_content_type("text", "calendar")).find_map(|p| calendar::read(p.text_contents()?));
    for part in m.html_bodies().filter(|p| !p.is_content_type("text", "calendar")).take(MAX_PARTS) {
        let page = match &part.body {
            PartType::Html(h) => {
                b.has_html = true;
                html::from_html_until(h, end)
            }
            PartType::Text(t) => html::from_text(t),
            _ => continue,
        };
        let before = b.page.blocks.len();
        if b.page.quoted.is_none() {
            b.page.quoted = page.quoted.map(|q| q + before);
        }
        b.page.blocks.extend(page.blocks);
        b.page.cut |= page.cut;
        for t in page.trackers.into_iter().take(200) {
            if !b.page.trackers.contains(&t) {
                b.page.trackers.push(t);
            }
        }
    }
    if let Some(i) = b.invitation.as_ref().filter(|_| b.page.blocks.is_empty()) {
        // It has no words but these
        b.page.blocks = html::from_text(&i.words()).blocks;
    }
    let used: HashSet<String> = b
        .page
        .blocks
        .iter()
        .filter_map(|x| match x {
            Block::Image { source: Source::Cid(c), .. } => Some(c.clone()),
            _ => None,
        })
        .collect();
    for (index, part) in m.attachments().enumerate() {
        let cid = part.content_id().map(id).unwrap_or_default();
        let mime = part.content_type().map_or("application/octet-stream".into(), |c| {
            format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")).to_lowercase()
        });
        let inline = used.contains(&cid);
        if inline {
            b.pictures.push((cid, part.contents().to_vec()));
        }
        b.attachments.push(Attachment { index, name: name(part, &mime), mime, size: part.contents().len() as u64, inline });
    }
    b.encrypted = m.root_part().content_type().is_some_and(|c| {
        let sub = c.subtype().unwrap_or_default().to_lowercase();
        sub == "encrypted" || (sub.ends_with("pkcs7-mime") && c.attribute("smime-type").is_none_or(|t| t.contains("enveloped")))
    });
    b
}

fn name(part: &mail_parser::MessagePart, mime: &str) -> String {
    let given = clean(part.attachment_name().unwrap_or_default());
    if !given.trim().is_empty() {
        return given.trim().chars().take(200).collect();
    }
    match (&part.body, mime) {
        (PartType::Message(m), _) => format!("{}.eml", clean(m.subject().unwrap_or(tr("mejl", "message")))),
        (_, "text/calendar") => tr("inbjudan.ics", "invitation.ics").into(),
        (_, m) => {
            let end = m.split('/').nth(1).filter(|e| e.len() < 8 && e.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("bin");
            format!("{}.{end}", tr("bilaga", "attachment"))
        }
    }
}

/// The place of the message itself, when it goes along as a file. Those who
/// got it without the others knowing are not told of there.
pub const WHOLE: usize = u32::MAX as usize;

/// One of the files, by its place in `Body::attachments`.
pub fn attachment(raw: &[u8], index: usize) -> Option<Vec<u8>> {
    safely(|| {
        if index == WHOLE {
            return Some(without_hidden(raw)).filter(|r| !r.is_empty());
        }
        let m = MessageParser::default().parse(raw)?;
        let part = m.attachments().nth(index)?;
        Some(part.contents().to_vec())
    })
    .flatten()
}

fn without_hidden(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let (mut head, mut hidden) = (true, false);
    for l in raw.split_inclusive(|b| *b == b'\n') {
        if head {
            if !matches!(l.first(), Some(b' ' | b'\t')) {
                let name = l.split(|b| *b == b':').next().unwrap_or_default().trim_ascii();
                hidden = name.eq_ignore_ascii_case(b"bcc") || name.eq_ignore_ascii_case(b"resent-bcc");
            }
            head = !l.trim_ascii().is_empty();
        }
        if !(head && hidden) {
            out.extend(l);
        }
    }
    out
}

/// The message as HTML, as the sender wrote it.
pub fn html_source(raw: &[u8]) -> Option<String> {
    safely(|| read_source(raw)).flatten()
}

fn read_source(raw: &[u8]) -> Option<String> {
    let m = MessageParser::default().parse(raw)?;
    let v: Vec<&str> = m
        .html_bodies()
        .filter_map(|p| match &p.body {
            PartType::Html(h) => Some(&**h),
            _ => None,
        })
        .collect();
    (!v.is_empty()).then(|| v.join("<hr>"))
}

/// The first words, for the list.
pub fn preview(page: &Page) -> String {
    let words = page.words(false, false);
    let mut s = String::new();
    for w in words.split_whitespace() {
        if s.len() + w.len() > 200 {
            break;
        }
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(w);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTER: &str = "Authentication-Results: mx.google.com;\r\n       dkim=pass header.i=@example.com;\r\n       spf=pass smtp.mailfrom=x;\r\n       dmarc=pass (p=NONE) header.from=example.com\r\nAuthentication-Results: evil; dmarc=fail\r\nFrom: =?utf-8?Q?Anna_=C3=85berg?= <anna@example.com>\r\nTo: Bo <bo@b.se>, c@d.se\r\nCc: Team: e@f.se, g@h.se;\r\nSubject: =?utf-8?B?TcO2dGUgcMOlIGZyZWRhZw==?=\r\nDate: Tue, 22 Dec 2026 10:00:00 +0100\r\nMessage-ID: <1@example.com>\r\nIn-Reply-To: <0@b.se>\r\nReferences: <a@b.se> <0@b.se>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=X\r\n\r\n--X\r\nContent-Type: multipart/related; boundary=Y\r\n\r\n--Y\r\nContent-Type: text/html; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<p>Hej p=E5 dig</p><img src=3D\"cid:bild@x\">\r\n--Y\r\nContent-Type: image/png; name=bild.png\r\nContent-ID: <bild@x>\r\nContent-Transfer-Encoding: base64\r\n\r\nAAEC\r\n--Y--\r\n--X\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"../\u{202E}fdp.exe\"\r\nContent-Transfer-Encoding: base64\r\n\r\nSGVq\r\n--X--\r\n";

    #[test]
    fn a_letter_in_a_letter() {
        use base64::Engine as _;
        let inner = LETTER.replace("boundary=X", "boundary=Z").replace("--X", "--Z");
        let coded = base64::engine::general_purpose::STANDARD.encode(&inner);
        let how = "Content-Type: message/rfc822\r\nContent-Disposition: attachment\r\n";
        for (how, data) in [(how.to_string(), &inner), (format!("{how}Content-Transfer-Encoding: base64\r\n"), &coded)] {
            let raw = format!(
                "From: b@b.se\r\nSubject: Fwd\r\nContent-Type: multipart/mixed; boundary=X\r\n\r\n--X\r\n\r\nSe\r\n--X\r\n{how}\r\n{data}\r\n--X--\r\n"
            );
            let b = body(raw.as_bytes());
            assert_eq!((b.attachments.len(), b.attachments[0].name.as_str()), (1, "Möte på fredag.eml"));
            let got = attachment(raw.as_bytes(), 0).unwrap();
            assert_eq!(head(&got).title(), "Möte på fredag");
            assert_eq!(body(&got).attachments.len(), 2);
        }
    }

    #[test]
    fn a_letter() {
        let h = head(LETTER.as_bytes());
        assert_eq!((h.from.name.as_str(), h.from.email.as_str()), ("Anna Åberg", "anna@example.com"));
        assert_eq!(h.subject, "Möte på fredag");
        assert_eq!((h.message_id.as_str(), h.refs.clone()), ("1@example.com", vec!["a@b.se".to_string(), "0@b.se".into()]));
        assert_eq!((h.to.len(), h.cc.len(), h.date), (2, 2, 1_797_930_000));
        assert!(h.attachments && h.auth == Auth::Pass && h.category == Category::Main);
        let b = body(LETTER.as_bytes());
        assert_eq!(b.page.words(false, true), "Hej på dig");
        assert_eq!(b.pictures, [("bild@x".to_string(), vec![0, 1, 2])]);
        let files: Vec<_> = b.attachments.iter().filter(|a| !a.inline).collect();
        assert_eq!((files.len(), files[0].name.as_str(), files[0].size), (1, "../fdp.exe", 3));
        assert_eq!(attachment(LETTER.as_bytes(), files[0].index).unwrap(), b"Hej");
        assert_eq!(preview(&b.page), "Hej på dig");
        assert!(html_source(LETTER.as_bytes()).unwrap().contains("Hej på"));
    }

    #[test]
    fn whom_to_trust() {
        let a = |s: &str| head(format!("{s}\r\nFrom: a@b.se\r\n\r\n").as_bytes()).auth;
        assert_eq!(a("Authentication-Results: mx.google.com; dmarc=fail (p=REJECT) header.from=b.se"), Auth::Fail);
        assert_eq!(
            a(
                "Authentication-Results: spf=pass (sender IP is 1.2.3.4)\r\n smtp.mailfrom=b.se; dkim=pass; dmarc=pass action=none;compauth=pass"
            ),
            Auth::Pass
        );
        // It is another domain than the one that is shown
        assert_eq!(a("Authentication-Results: mx.google.com; dmarc=pass header.from=evil.com"), Auth::Fail);
        assert_eq!(a("Authentication-Results: mx.google.com; dmarc=pass header.from=b.se\r\nFrom: x@evil.com"), Auth::Fail);
        // The sender's own words between the quotes, and in the comments
        let spf = "Authentication-Results: mx.google.com; spf=pass (x; dmarc=pass) smtp.mailfrom=\"x; dmarc=pass \"@evil.com;";
        assert_eq!(a(&format!("{spf} dmarc=fail header.from=b.se")), Auth::Fail);
        assert_eq!(a("Authentication-Results: mx.google.com; dmarc=pass; dmarc=fail"), Auth::Doubt);
        // Domains that have no rules of their own
        let g = |s: &str| head(format!("Authentication-Results: mx.google.com; {s}\r\nFrom: a@bosse.se\r\n\r\n").as_bytes()).auth;
        assert_eq!(g("spf=softfail (x) smtp.mailfrom=x@bosse.se"), Auth::Doubt);
        assert_eq!(g("dkim=pass header.i=@post.bosse.se header.s=x; spf=softfail smtp.mailfrom=x@bosse.se"), Auth::Pass);
        assert_eq!(g("dkim=pass header.i=@evil.com; spf=pass smtp.mailfrom=x@evil.com"), Auth::Unproven);
        assert_eq!(g("spf=pass smtp.mailfrom=x@bosse.se; dmarc=none"), Auth::Pass);
        // From somebody else's server, or none at all
        assert_eq!(a("Authentication-Results: mx.evil.com; dmarc=pass"), Auth::Unknown);
        assert_eq!(a("X: y"), Auth::Unknown);
        // One that came with the message, below that of the server
        assert_eq!(a("Authentication-Results: mx.google.com; dmarc=fail\r\nAuthentication-Results: mx.google.com; dmarc=pass"), Auth::Fail);
    }

    #[test]
    fn kinds() {
        let c = |s: &str| head(format!("{s}\r\n\r\n").as_bytes()).category;
        assert_eq!(c("From: anna@b.se"), Category::Main);
        assert_eq!(c("From: notifications@github.com\r\nList-Unsubscribe: <https://x.y>"), Category::Notice);
        assert_eq!(c("From: hej@butik.se\r\nList-Unsubscribe: <https://x.y>"), Category::News);
        assert_eq!(c("From: lista@b.se\r\nList-Id: <x>\r\nList-Post: <mailto:lista@b.se>"), Category::Main);
        assert_eq!(c("From: no-reply@bank.se"), Category::Notice);
    }

    #[test]
    fn ways_out() {
        let u = |s: &str| head(format!("From: a@b.se\r\n{s}\r\n\r\n").as_bytes()).unsubscribe;
        let v = u(
            "List-Unsubscribe: <mailto:bort@b.se?subject=x>,\r\n <https://b.se/u?id=1>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click",
        );
        assert_eq!(
            (v.one_click.as_deref(), v.mail.as_deref(), v.web),
            (Some("https://b.se/u?id=1"), Some("mailto:bort@b.se?subject=x"), None)
        );
        assert!(u("List-Unsubscribe: <http://b.se/u>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click").one_click.is_none());
        assert!(!u("List-Unsubscribe: <javascript:x>").any());
    }

    #[test]
    fn an_invitation() {
        let b = body(b"From: a@b.se\r\nContent-Type: text/calendar\r\n\r\nBEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Lunch\\, stor\r\nDTSTART:20261224T110000Z\r\nEND:VEVENT\r\n");
        let w = b.page.words(false, true);
        assert!(w.contains("Lunch, stor") && w.contains("2026"), "{w}");
    }

    #[test]
    fn rubbish_does_no_harm() {
        for raw in [
            &b""[..],
            b"\0\0\0",
            b"From:",
            b"Content-Type: multipart/mixed; boundary=\"\"\r\n\r\n--\r\n--",
            b"Content-Type: multipart/mixed; boundary=X\r\n\r\n--X\r\n",
        ] {
            head(raw);
            body(raw);
            assert!(attachment(raw, 9).is_none());
        }
    }
}
