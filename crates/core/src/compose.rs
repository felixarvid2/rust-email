//! Writing: drafts, answers and what is finally sent.

use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, UNIX_EPOCH};

use lettre::message::header::{ContentTransferEncoding, ContentType};
use lettre::message::{Attachment, Body, Mailbox, MultiPart, SinglePart};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use regex::Regex;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::address::{Address, parse_list, valid, write_list};
use crate::message::Head;
use crate::{files, html, links, secrets, sv, tr, when};

/// What both providers take, before it grows by a third on the way.
pub const MAX_FILES: u64 = 20_000_000;
/// A draft goes to the server again each time that it has been changed.
const MOST_IN_DRAFT: u64 = 6_000_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    New,
    Reply,
    ReplyAll,
    Forward,
}

pub fn forwarded(subject: &str) -> String {
    if is_forward(subject) { subject.to_string() } else { format!("Fwd: {subject}") }
}

pub fn is_forward(subject: &str) -> bool {
    FWD.is_match(subject)
}

/// As it stands while it is written.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub kind: Kind,
    /// One of the account's other addresses, or nothing for its own.
    pub from: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    /// Markdown: **bold**, lists and links come out as such.
    pub body: String,
    /// There are backslashes in it before what would else be taken for marks.
    /// Otherwise a backslash is what the user has written, and nothing more.
    pub escaped: bool,
    /// Who wrote what is answered, and when.
    pub quote_head: String,
    pub quote: String,
    /// The same with its tables, links and pictures, for those that can show
    /// it. The pictures are among the files.
    pub quote_html: String,
    pub files: Vec<PathBuf>,
    /// The message that is answered: its id, and those before it.
    pub answers: String,
    pub refs: Vec<String>,
    /// Files of a message that is sent on: where the copy is, and in which
    /// message and place it can be found again when the copy is gone.
    pub carried: Vec<(PathBuf, i64, usize)>,
    /// The store's name for that message, which it keeps as long as this does.
    pub source: String,
    /// Written by Kuvert to get the user off a list. Whom it goes to does not
    /// become somebody that the user knows.
    pub robot: bool,
    /// Days until the user wants to know if nobody has answered.
    pub remind: Option<u32>,
    /// The answer to an invitation, for the calendar that sent it.
    pub calendar: String,
    /// Which one on the server it goes on from, by the store's name for it.
    /// That one goes to the trash when this is sent or thrown away.
    pub copy: String,
    /// The id of what Kuvert has put among the drafts on the server for this
    /// one. That goes for good when there is a newer, or when this is sent.
    pub mine: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Built {
    pub raw: Vec<u8>,
    pub message_id: String,
    pub recipients: Vec<String>,
}

static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:re|sv|aw|antw|ang)\s*(?:\[\d+\])?:").expect("a rule"));
static FWD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:fwd?|vb|vs|wg|vidarebefordrat)\s*:").expect("a rule"));

impl Draft {
    pub fn is_empty(&self) -> bool {
        [&self.to, &self.cc, &self.bcc, &self.body].iter().all(|s| s.trim().is_empty())
            && self.files.is_empty()
            && (self.kind != Kind::New || self.subject.trim().is_empty())
    }

    /// An answer to a message, or the message sent on. `own`: the user's
    /// addresses, which are not to be written to.
    pub fn answer(kind: Kind, h: &Head, words: &str, own: &[String]) -> Self {
        let mine = |a: &Address| own.iter().any(|o| a.is(o));
        let mut d = Self { kind, ..Self::default() };
        if kind == Kind::Forward {
            d.subject = forwarded(&h.subject);
            let mut s = format!(
                "---------- {} ----------\n{}: {}\n{}: {}\n{}: {}\n{}: {}",
                tr("Vidarebefordrat mejl", "Forwarded message"),
                tr("Från", "From"),
                h.from.full(),
                tr("Datum", "Date"),
                when::full(h.date),
                tr("Ämne", "Subject"),
                h.subject,
                tr("Till", "To"),
                write_list(&h.to)
            );
            if !h.cc.is_empty() {
                s.push_str(&format!("\n{}: {}", tr("Kopia", "Cc"), write_list(&h.cc)));
            }
            d.quote_head = s;
        } else {
            d.subject = if RE.is_match(&h.subject) { h.subject.clone() } else { format!("Re: {}", h.subject) };
            // To one's own message, the answer goes to those who got it
            let to: Vec<Address> = if mine(&h.from) {
                h.to.clone()
            } else if h.reply_to.is_empty() {
                vec![h.from.clone()]
            } else {
                h.reply_to.clone()
            };
            if kind == Kind::ReplyAll {
                let mut cc: Vec<Address> = vec![];
                for a in h.to.iter().chain(&h.cc) {
                    if !mine(a) && !to.iter().chain(&cc).any(|t| t.is(&a.email)) {
                        cc.push(a.clone());
                    }
                }
                d.cc = write_list(&cc);
            }
            d.to = write_list(&to);
            d.answers = h.message_id.clone();
            d.refs = h.refs.clone();
            d.quote_head = if sv() {
                format!("Den {} skrev {}:", when::full(h.date), h.from.full())
            } else {
                format!("On {} {} wrote:", when::full(h.date), h.from.full())
            };
        }
        d.quote = words.trim().to_string();
        d
    }

    /// From a link to an address. Only these fields: a page must not be able
    /// to attach a file or set another header.
    pub fn from_mailto(link: &str) -> Option<Self> {
        let u = Url::parse(link).ok().filter(|u| u.scheme() == "mailto")?;
        let decode = |s: &str| {
            // "+" is itself here, unlike in a form
            url::form_urlencoded::parse(format!("x={}", s.replace('+', "%2B").replace('&', "%26").replace('=', "%3D")).as_bytes())
                .next()
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default()
        };
        let line = |s: &str| crate::address::clean(&decode(s));
        let mut d = Self { to: line(u.path()), ..Self::default() };
        for p in u.query().unwrap_or_default().split('&') {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            let list = |old: &str| [old, &line(v)].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ");
            match k.to_lowercase().as_str() {
                "to" => d.to = list(&d.to),
                "cc" => d.cc = list(&d.cc),
                "bcc" => d.bcc = list(&d.bcc),
                "subject" => d.subject = line(v),
                "body" => d.body = decode(v).replace("\r\n", "\n").chars().filter(|c| *c == '\n' || !c.is_control()).collect(),
                _ => {}
            }
        }
        Some(d)
    }

    /// One that was begun in another program, to go on with here. Its files are
    /// not in it yet. Not one that would lose something by it.
    pub fn from_server(raw: &[u8], copy: &str) -> Result<Self, String> {
        let h = crate::message::head(raw);
        let body = crate::message::body(raw);
        if body.encrypted {
            return Err(tr(
                "Utkastet är krypterat och går bara att fortsätta på där det skrevs.",
                "The draft is encrypted, and can only be gone on with where it was written.",
            )
            .into());
        }
        if body.broken {
            return Err(tr(
                "Kuvert klarar inte att läsa utkastet. Fortsätt på det där det skrevs.",
                "Kuvert is not able to read the draft. Go on with it where it was written.",
            )
            .into());
        }
        if body.page.cut {
            return Err(tr(
                "Utkastet är för långt för Kuvert. Fortsätt på det där det skrevs.",
                "The draft is too long for Kuvert. Go on with it where it was written.",
            )
            .into());
        }
        let mut refs = h.refs;
        let answers = refs.pop().unwrap_or_default();
        let [to, cc, bcc] = crate::message::addressed(raw);
        let mut page = body.page;
        let (quote_head, quoted) = take_quote(&mut page).unwrap_or_default();
        let (words, escaped) = written(&page, body.has_html);
        Ok(Self {
            kind: if answers.is_empty() { Kind::New } else { Kind::Reply },
            to,
            cc,
            bcc,
            subject: h.subject,
            body: words,
            escaped,
            quote_head,
            quote: quoted.words(false, true),
            quote_html: if body.has_html { quoted.for_letter(|_| None).unwrap_or_default() } else { String::new() },
            answers,
            refs,
            copy: copy.into(),
            source: copy.into(),
            ..Self::default()
        })
    }

    /// To leave a list, as the list has asked for it: to one address, with a
    /// line that says from what. The rest of what the link may ask for could
    /// be words in the user's mouth.
    pub fn leave(link: &str) -> Option<Self> {
        let d = Self::from_mailto(link)?;
        let to = parse_list(&d.to).into_iter().map(|a| a.email).find(|a| valid(a))?;
        let short = |s: &str| s.trim().chars().take(120).collect::<String>();
        let subject = Some(short(&d.subject)).filter(|s| !s.is_empty()).unwrap_or_else(|| "unsubscribe".into());
        // Some old lists only read the text: "signoff the-list"
        let body = short(d.body.trim().lines().next().unwrap_or_default());
        Some(Self { to, subject, body, robot: true, ..Self::default() })
    }

    fn people(&self) -> [Vec<Address>; 3] {
        [&self.to, &self.cc, &self.bcc].map(|s| parse_list(s))
    }

    /// What stops it from being sent.
    pub fn problem(&self) -> Option<String> {
        let all = self.people();
        let mut all = all.iter().flatten();
        let Some(first) = all.next() else {
            return Some(tr("Skriv en mottagare.", "Write a recipient.").into());
        };
        let bad = std::iter::once(first).chain(all).find(|a| !valid(&a.email))?;
        Some(if sv() { format!("”{}” är ingen adress.", bad.email) } else { format!("“{}” is not an address.", bad.email) })
    }

    /// What is worth asking about first.
    pub fn doubts(&self) -> Vec<String> {
        static SAYS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\b(bifoga(?:r|t|de|d)?|bilag(?:a|an|or|orna)|bifogad\w*|medsänd\w*|attach(?:ed|ing|ment|ments)|enclosed)\b")
                .expect("a rule")
        });
        let mut v = vec![];
        if self.files.is_empty() && SAYS.is_match(&format!("{} {}", self.subject, self.body)) && self.kind != Kind::Forward {
            v.push(tr("Du skriver om en bilaga, men det finns ingen med.", "You mention an attachment, but there is none.").into());
        }
        if self.subject.trim().is_empty() {
            v.push(tr("Mejlet har inget ämne.", "The message has no subject.").into());
        }
        if self.body.trim().is_empty() && self.files.is_empty() && self.kind != Kind::Forward {
            v.push(tr("Mejlet är tomt.", "The message is empty.").into());
        }
        // Where the agent did not know, it leaves this for the user
        if self.body.contains("[…]") || self.body.contains("[...]") {
            v.push(
                tr(
                    "Det står […] kvar i mejlet, där något ska fyllas i.",
                    "There is a […] left in the message, where something is to be filled in.",
                )
                .into(),
            );
        }
        let seen: usize = self.people()[..2].iter().map(Vec::len).sum();
        if seen > 15 {
            v.push(if sv() {
                format!("Alla {seen} mottagare ser varandras adresser. Hemlig kopia döljer dem.")
            } else {
                format!("All {seen} recipients see each other's addresses. Bcc hides them.")
            });
        }
        v
    }

    pub fn build(&self, from: &Address) -> Result<Built, String> {
        match self.problem() {
            Some(p) => Err(p),
            None => self.assemble(from, false),
        }
    }

    /// As it is so far, for the drafts on the server: without the addresses
    /// that are only half written, and with those that are hidden. None when
    /// its files are too large to go there again and again.
    pub fn unfinished(&self, from: &Address) -> Result<Option<Built>, String> {
        let size: u64 = self.files.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
        if size > MOST_IN_DRAFT {
            return Ok(None);
        }
        let whole = |s: &str| write_list(&parse_list(s).into_iter().filter(|a| valid(&a.email)).collect::<Vec<_>>());
        let d = Self { to: whole(&self.to), cc: whole(&self.cc), bcc: whole(&self.bcc), calendar: String::new(), ..self.clone() };
        d.assemble(from, true).map(Some)
    }

    fn assemble(&self, from: &Address, draft: bool) -> Result<Built, String> {
        // Not the computer's name, which the usual programs give away
        let message_id = format!("{}@{}", secrets::hex(&secrets::random::<16>()?), from.domain());
        let mailbox = |a: &Address| -> Result<Mailbox, String> {
            let email = a.email.parse().map_err(|_| format!("{}: {}", a.email, tr("ingen giltig adress", "not a valid address")))?;
            Ok(Mailbox::new(Some(a.name.clone()).filter(|n| !n.is_empty()), email))
        };
        let [to, cc, bcc] = self.people();
        let now = UNIX_EPOCH + Duration::from_secs(when::now().max(0).unsigned_abs());
        let mut m = lettre::Message::builder().from(mailbox(from)?).subject(self.subject.replace(['\r', '\n'], " ").trim()).date(now);
        for a in &to {
            m = m.to(mailbox(a)?);
        }
        for a in &cc {
            m = m.cc(mailbox(a)?);
        }
        if draft {
            m = m.keep_bcc();
            for a in &bcc {
                m = m.bcc(mailbox(a)?);
            }
        }
        m = m.message_id(Some(format!("<{message_id}>")));
        if !self.answers.is_empty() {
            let mut refs = self.refs.clone();
            refs.retain(|r| *r != self.answers);
            refs.push(self.answers.clone());
            if refs.len() > 21 {
                refs.drain(1..refs.len() - 20);
            }
            let refs: Vec<String> = refs.iter().map(|r| format!("<{r}>")).collect();
            m = m.in_reply_to(format!("<{}>", self.answers)).references(refs.join(" "));
        }
        let mut recipients: Vec<String> = vec![];
        for a in to.iter().chain(&cc).chain(&bcc) {
            if !recipients.iter().any(|r| r.eq_ignore_ascii_case(&a.email)) {
                recipients.push(a.email.clone());
            }
        }
        // Without this lettre refuses a message with only hidden recipients
        let envelope = envelope(&from.email, if draft { std::slice::from_ref(&from.email) } else { &recipients })?;
        m = m.envelope(envelope);
        let mut words = MultiPart::alternative().singlepart(SinglePart::plain(self.plain())).singlepart(SinglePart::html(self.html()));
        if !self.calendar.is_empty() {
            let kind = ContentType::parse("text/calendar; charset=utf-8; method=REPLY").map_err(|e| e.to_string())?;
            words = words.singlepart(SinglePart::builder().header(kind).body(self.calendar.clone()));
        }
        let mut size = 0;
        let (mut attached, mut within) = (vec![], vec![]);
        let seen = self.seen();
        for p in &self.files {
            let shown = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let explain = |e: std::io::Error| format!("{shown}: {e}");
            let meta = std::fs::metadata(p).map_err(explain)?;
            if !meta.is_file() {
                return Err(format!("{shown}: {}", tr("inte en fil", "not a file")));
            }
            size += meta.len();
            if size > MAX_FILES {
                let max = crate::size(MAX_FILES);
                return Err(if sv() {
                    format!("Bilagorna är för stora. Tillsammans får de vara högst {max}.")
                } else {
                    format!("The attachments are too large. Together they can be at most {max}.")
                });
            }
            let data = std::fs::read(p).map_err(explain)?;
            if let Some((name, _)) = seen.iter().find(|(_, s)| *s == p) {
                let kind = ContentType::parse(files::mime(&shown)).map_err(|e| e.to_string())?;
                within.push(Attachment::new_inline_with_name(name.clone(), files::safe_name(&shown)).body(data, kind));
                continue;
            }
            // A message in a message may only be sent as it is
            let whole = |l: &[u8]| l.len() < 990 && l.ends_with(b"\r\n") && !l[..l.len() - 2].iter().any(|b| b"\r\0".contains(b));
            let plain = || data.is_ascii() && data.split_inclusive(|b| *b == b'\n').all(whole);
            let a = Attachment::new(files::safe_name(&shown));
            attached.push(if shown.to_lowercase().ends_with(".eml") && plain() {
                let kind = ContentType::parse("message/rfc822").map_err(|e| e.to_string())?;
                a.body(Body::dangerous_pre_encoded(data, ContentTransferEncoding::SevenBit), kind)
            } else {
                a.body(data, ContentType::parse(files::mime(&shown)).map_err(|e| e.to_string())?)
            });
        }
        if !within.is_empty() {
            words = within.into_iter().fold(MultiPart::related().multipart(words), MultiPart::singlepart);
        }
        let message = if attached.is_empty() {
            m.multipart(words)
        } else {
            m.multipart(attached.into_iter().fold(MultiPart::mixed().multipart(words), MultiPart::singlepart))
        };
        Ok(Built { raw: message.map_err(|e| e.to_string())?.formatted(), message_id, recipients })
    }

    /// The file that a picture in what is sent on is in, as long as it is there.
    fn seen(&self) -> Vec<(String, &PathBuf)> {
        let all = self.carried.iter().filter(|(p, ..)| self.files.contains(p));
        all.map(|(p, _, i)| (picture(*i), p)).filter(|(name, _)| self.quote_html.contains(&format!("\"cid:{name}\""))).collect()
    }

    fn plain(&self) -> String {
        static ESCAPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\([\\*_~`\[\]<&#>+=.)-])").expect("a rule"));
        let body = self.body.trim_end();
        let mut s = if self.escaped { ESCAPED.replace_all(body, "$1").into_owned() } else { body.to_string() };
        if !self.quote_head.is_empty() {
            s.push_str("\n\n");
            s.push_str(&self.quote_head);
            s.push('\n');
            if self.kind == Kind::Forward {
                s.push('\n');
                s.push_str(&self.quote);
            } else {
                for l in self.quote.lines() {
                    s.push_str(if l.starts_with('>') || l.is_empty() { ">" } else { "> " });
                    s.push_str(l);
                    s.push('\n');
                }
            }
        }
        s.trim_start_matches('\n').trim_end().to_string() + "\n"
    }

    fn html(&self) -> String {
        let mut s = String::from(
            "<!doctype html><html><body style=\"font-family:system-ui,-apple-system,'Segoe UI',Roboto,sans-serif;font-size:15px;line-height:1.5\">",
        );
        s.push_str(&markdown(&self.body, self.escaped));
        if !self.quote_head.is_empty() {
            let lines = |t: &str| escape(t).replace('\n', "<br>");
            s.push_str(&format!("<br><div class=\"gmail_quote\"><div>{}</div>", lines(&self.quote_head)));
            let style = if self.kind == Kind::Forward {
                "margin:12px 0 0"
            } else {
                "margin:8px 0 0;border-left:2px solid #c0c0c0;padding-left:12px;color:#555"
            };
            static PICTURE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<img src="cid:([^"]*)"[^>]*>"#).expect("a rule"));
            let there = self.seen();
            // Without those that the user has taken away
            let seen = |c: &regex::Captures| if there.iter().any(|(n, _)| *n == c[1]) { c[0].to_string() } else { String::new() };
            let quote =
                if self.quote_html.is_empty() { lines(&self.quote) } else { PICTURE.replace_all(&self.quote_html, seen).into_owned() };
            // What is sent on is as it was, and not somebody's quote
            let what = if self.kind == Kind::Forward { "div" } else { "blockquote" };
            s.push_str(&format!("<{what} class=\"gmail_quote\" style=\"{style}\">{quote}</{what}></div>"));
        }
        s.push_str("</body></html>");
        s
    }
}

/// What a picture that is sent on is called within the message.
pub fn picture(index: usize) -> String {
    format!("p{index}@kuvert")
}

pub fn envelope(from: &str, to: &[String]) -> Result<lettre::address::Envelope, String> {
    let parse = |a: &str| a.parse::<lettre::Address>().map_err(|e| format!("{a}: {e}"));
    let to = to.iter().map(|a| parse(a)).collect::<Result<Vec<_>, _>>()?;
    lettre::address::Envelope::new(Some(parse(from)?), to).map_err(|e| e.to_string())
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// What is answered, if it is all that stands last: it is not written on, and
/// keeps its tables and links. First who wrote it.
fn take_quote(p: &mut html::Page) -> Option<(String, html::Page)> {
    let from = p.quoted?;
    let mut rest = p.blocks.get(from + 1..).filter(|r| !r.is_empty())?.to_vec();
    for b in &mut rest {
        if let html::Block::Text { quote, .. } = b {
            *quote = quote.checked_sub(1)?;
        }
    }
    let html::Block::Text { quote: 0, kind: html::Kind::Text, spans } = &p.blocks[from] else { return None };
    let words: String = spans.iter().map(|s| s.text.as_str()).collect();
    // What stands above it in the same paragraph is the user's own
    let mut own = html::who_wrote(&words)?;
    let head = words[own..].trim().to_string();
    let mut above = vec![];
    for s in spans {
        let n = own.min(s.text.len());
        own -= n;
        above.push(html::Span { text: s.text[..n].into(), ..s.clone() });
    }
    above.retain(|s| !s.text.is_empty());
    p.blocks.truncate(from);
    if above.iter().any(|s| !s.text.trim().is_empty()) {
        if let Some(l) = above.last_mut() {
            l.text = l.text.trim_end().into();
        }
        above.retain(|s| !s.text.is_empty());
        p.blocks.push(html::Block::Text { spans: above, kind: html::Kind::Text, quote: 0 });
    }
    p.quoted = None;
    Some((head, html::Page { blocks: rest, ..html::Page::default() }))
}

/// The words of a page to write on, and whether some are escaped: with no
/// more of that, and no fewer marks, than what comes out the same again when
/// it is sent.
fn written(p: &html::Page, marks: bool) -> (String, bool) {
    let as_is = p.words(false, true);
    // Two stars in a text without other marks are meant to be bold
    let tight = |s: &str| if marks { s.to_string() } else { s.replace("**", "") }.split_whitespace().collect::<String>();
    let want = tight(&as_is);
    let same = |(s, escaped): &(String, bool)| tight(&html::from_html(&markdown(s, *escaped)).words(false, true)) == want;
    let first = if marks { p.markdown(true, false) } else { as_is.clone() };
    let others = [true, false].into_iter().filter(|m| marks || !m).map(|m| (p.markdown(m, true), true));
    // Rather a mark too many than that the links are gone
    let last = if marks { (p.markdown(true, true), true) } else { (as_is, false) };
    std::iter::once((first, false)).chain(others).find(same).unwrap_or(last)
}

/// What is written, as HTML. HTML in it is only text, and line breaks stay.
fn markdown(s: &str, escaped: bool) -> String {
    // One that nobody uses stands for the backslashes meanwhile
    const SLASH: &str = "\u{f8f0}";
    let (mut skipped, plain) = (0, if escaped { s.to_string() } else { s.replace('\\', SLASH) });
    let events = Parser::new_ext(&plain, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES).filter_map(|e| match e {
        Event::Html(t) | Event::InlineHtml(t) => Some(Event::Text(t)),
        Event::SoftBreak => Some(Event::HardBreak),
        // A picture elsewhere would tell its owner who opened the message
        Event::Start(Tag::Image { .. }) | Event::End(TagEnd::Image) => None,
        Event::Start(Tag::Link { ref dest_url, .. }) if links::allowed(dest_url).is_none() => {
            skipped += 1;
            None
        }
        Event::End(TagEnd::Link) if skipped > 0 => {
            skipped -= 1;
            None
        }
        e => Some(e),
    });
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, events);
    if escaped { out } else { out.replace(SLASH, "\\") }
}

/// What Enter does in a list.
#[derive(Debug, PartialEq)]
pub enum Enter {
    /// The next line begins with this.
    Next(String),
    /// Nothing was written after the sign: the list ends, and it goes away.
    End,
    /// It is no list.
    No,
}

/// `line` as it is before the cursor, and what is after it.
pub fn enter(line: &str, after: &str) -> Enter {
    let words = line.trim_start_matches(' ');
    let deep = &line[..line.len() - words.len()];
    let Some((sign, rest)) = words.split_once(' ') else { return Enter::No };
    let next = match sign {
        "-" | "*" | "•" => sign.to_string(),
        _ => {
            let end = sign.chars().last().filter(|c| matches!(c, '.' | ')'));
            let Some(n) = end.and_then(|e| sign.strip_suffix(e)).filter(|n| n.len() < 4).and_then(|n| n.parse::<u32>().ok()) else {
                return Enter::No;
            };
            format!("{}{}", n + 1, end.unwrap_or('.'))
        }
    };
    if !rest.trim().is_empty() {
        Enter::Next(format!("{deep}{next} "))
    } else if after.trim().is_empty() {
        Enter::End
    } else {
        Enter::No
    }
}

/// Words that are to lead to an address.
pub fn link(words: &str, to: &str) -> Option<String> {
    let to = to.trim();
    let one = !words.trim().is_empty() && !words.contains(['\n', '[', ']']) && Url::parse(words.trim()).is_err();
    let fits = (to.starts_with("https://") || to.starts_with("http://")) && !to.contains(char::is_whitespace) && Url::parse(to).is_ok();
    (one && fits).then(|| format!("[{words}]({})", to.replace('(', "%28").replace(')', "%29")))
}

/// How a letter in what is written will look: bits, for each byte of a line.
pub mod shape {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const LINK: u8 = 4;
    /// A sign that says how to write the others, and is not seen itself.
    pub const SIGN: u8 = 8;
    pub const WRONG: u8 = 16;
}

pub fn shapes(line: &str, escaped: bool) -> Vec<u8> {
    let mut v = vec![0; line.len()];
    if !line.contains(['*', '_', '#', '[', '~']) {
        return v;
    }
    // As in markdown() above, but each letter stays where it is
    let plain = if escaped { line.to_string() } else { line.replace('\\', "\u{1}") };
    let mut set = |r: std::ops::Range<usize>, bit: u8| v[r].iter_mut().for_each(|b| *b |= bit);
    for (e, r) in Parser::new_ext(&plain, Options::ENABLE_STRIKETHROUGH).into_offset_iter() {
        let Event::Start(tag) = e else { continue };
        let (bit, first, last) = match tag {
            Tag::Strong => (shape::BOLD, 2, 2),
            Tag::Emphasis => (shape::ITALIC, 1, 1),
            Tag::Strikethrough => {
                (0, if plain[r.clone()].starts_with("~~") { 2 } else { 1 }, if plain[r.clone()].ends_with("~~") { 2 } else { 1 })
            }
            Tag::Heading { .. } => {
                let signs = plain[r.clone()].bytes().take_while(|b| *b == b'#').count();
                (shape::BOLD, signs, 0)
            }
            Tag::Link { ref dest_url, .. } if links::allowed(dest_url).is_some() => {
                let Some(end) = plain[r.clone()].rfind("](") else { continue };
                (shape::LINK, 1, r.len() - end)
            }
            _ => continue,
        };
        if first + last > r.len() {
            continue;
        }
        set(r.start + first..r.end - last, bit);
        set(r.start..r.start + first, shape::SIGN);
        set(r.end - last..r.end, shape::SIGN);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message;

    /// Each letter as what it is: b, i, l, s for a sign, and . for the rest.
    fn shaped(line: &str) -> String {
        let letter = |b: u8| match b {
            0 => '.',
            _ if b & shape::SIGN != 0 => 's',
            _ if b & shape::LINK != 0 => 'l',
            3 => 'x',
            shape::BOLD => 'b',
            shape::ITALIC => 'i',
            _ => '?',
        };
        shapes(line, false).into_iter().map(letter).collect()
    }

    #[test]
    fn lists_go_on() {
        let next = |s: &str| Enter::Next(s.into());
        assert_eq!(enter("- ett", ""), next("- "));
        assert_eq!(enter("  * ett", " två"), next("  * "));
        assert_eq!(enter("9. nio", ""), next("10. "));
        assert_eq!(enter("1) ett", ""), next("2) "));
        assert_eq!(enter("- ", " "), Enter::End);
        for no in ["", "hej", "-", "- ".trim(), "2026. Det", "a. b", "-5 grader", "1.5 liter"] {
            assert_eq!(enter(no, ""), Enter::No, "{no}");
        }
        assert_eq!(enter("- ", "ord"), Enter::No);
    }

    #[test]
    fn words_that_lead_somewhere() {
        assert_eq!(link("vår sida", " https://a.se/b_(c) ").as_deref(), Some("[vår sida](https://a.se/b_%28c%29)"));
        for (words, to) in [
            ("", "https://a.se"),
            ("a\nb", "https://a.se"),
            ("a", "javascript:x"),
            ("a", "https://a.se och"),
            ("https://b.se", "https://a.se"),
        ] {
            assert_eq!(link(words, to), None);
        }
    }

    #[test]
    fn how_letters_look() {
        assert_eq!(shaped("a **bc** d"), "..ssbbss..");
        assert_eq!(shaped("*a **b** c*"), "siissxssiis");
        assert_eq!(shaped("- _a_ 2*3*4"), "..sis..sis.");
        assert_eq!(shaped("# Ett"), "sbbbb");
        assert_eq!(shaped("[a](https://b.se)"), "sl".to_string() + &"s".repeat(15));
        assert_eq!(shaped("[a](javascript:b)"), ".".repeat(17));
        // A backslash is only that
        assert_eq!(shaped("a\\*b* * c"), "..sis....");
        for s in ["å*ö*", "**", "****", "*", "[](", "[](http://a)", "~a~~", "~~å~~", "#", "**å", "\\", "* * *"] {
            assert_eq!(shapes(s, false).len(), s.len());
            shapes(s, true);
        }
    }

    fn me() -> Address {
        Address::new("Felix Öberg", "jag@exempel.se")
    }

    fn head() -> Head {
        Head {
            subject: "Möte".into(),
            from: Address::new("Anna", "anna@b.se"),
            to: vec![me(), Address::new("Bo", "bo@b.se")],
            cc: vec![Address::new("", "c@d.se"), Address::new("", "ANNA@b.se")],
            message_id: "2@b.se".into(),
            refs: vec!["1@b.se".into()],
            date: 1_797_930_000,
            ..Head::default()
        }
    }

    #[test]
    fn sent_and_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("räkning.pdf");
        std::fs::write(&file, b"%PDF").unwrap();
        let d = Draft {
            to: "Bo Ek <bo@b.se>".into(),
            bcc: "Hemlig <hemlig@b.se>".into(),
            subject: "Hej på dig\r\nBcc: x@y.se".into(),
            body: "Hej **Bo**!\nRad två <script>x</script>\n\n- ett\n- två\n\n[bra](https://a.se) [dålig](javascript:x) ![bild](https://spion.se/x)".into(),
            files: vec![file],
            ..Draft::default()
        };
        let b = d.build(&me()).unwrap();
        let text = String::from_utf8_lossy(&b.raw).into_owned();
        assert!(!text.contains("hemlig@b.se") && !text.contains("\r\nBcc:"));
        assert_eq!(b.recipients, ["bo@b.se", "hemlig@b.se"]);
        assert!(b.message_id.ends_with("@exempel.se"));
        let h = message::head(&b.raw);
        assert_eq!((h.from, h.message_id.as_str(), h.subject.as_str()), (me(), b.message_id.as_str(), "Hej på dig  Bcc: x@y.se"));
        let got = message::body(&b.raw);
        let words = got.page.words(false, true);
        assert!(words.contains("Hej Bo!\nRad två <script>x</script>") && words.contains("• ett"), "{words}");
        assert_eq!(got.page.links().iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), ["https://a.se/"]);
        assert!(got.page.remote().is_empty() && got.page.trackers.is_empty());
        assert_eq!((got.attachments.len(), got.attachments[0].name.as_str()), (1, "räkning.pdf"));
    }

    #[test]
    fn answers() {
        let own = vec!["jag@exempel.se".to_string()];
        let d = Draft::answer(Kind::ReplyAll, &head(), "Ska vi ses?\n\n> förut", &own);
        assert_eq!((d.to.as_str(), d.cc.as_str(), d.subject.as_str()), ("Anna <anna@b.se>", "Bo <bo@b.se>, c@d.se", "Re: Möte"));
        let b = Draft { body: "Ja".into(), ..d }.build(&me()).unwrap();
        let h = message::head(&b.raw);
        assert_eq!(h.refs, ["1@b.se", "2@b.se"]);
        let page = message::body(&b.raw).page;
        assert_eq!(page.words(false, false), "Ja");
        assert!(page.words(false, true).contains("Ska vi ses?"));
        // To one's own, and where the sender wants it
        let mut h = head();
        h.from = me();
        assert!(Draft::answer(Kind::Reply, &h, "", &own).to.contains("bo@b.se"));
        h = head();
        h.reply_to = vec![Address::new("", "svar@b.se")];
        h.subject = "SV: Möte".into();
        let d = Draft::answer(Kind::Reply, &h, "", &own);
        assert_eq!((d.to.as_str(), d.subject.as_str(), d.cc.as_str()), ("svar@b.se", "SV: Möte", ""));
        let d = Draft::answer(Kind::Forward, &h, "text", &own);
        assert!(d.to.is_empty() && d.subject == "Fwd: SV: Möte" && d.quote_head.contains("anna@b.se") && d.answers.is_empty());
    }

    #[test]
    fn sent_on_with_its_tables_and_pictures() {
        let dir = std::env::temp_dir().join(format!("kuvert-on-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let [hus, pdf] = ["hus.png", "avtal.pdf"].map(|n| dir.join(n));
        std::fs::write(&hus, b"\x89PNG").unwrap();
        std::fs::write(&pdf, "x").unwrap();
        let page = html::from_html(
            "<table><tr><td>Kaffe</td><td>45 kr</td></tr></table><p><a href='https://a.example/x'>Mer</a></p><img src='cid:q'>",
        );
        let mut d = Draft::answer(Kind::Forward, &head(), &page.words(false, true), &[]);
        (d.to, d.body) = ("bo@b.se".into(), "Se här".into());
        d.quote_html = page.for_letter(|_| Some(format!("cid:{}", picture(3)))).unwrap();
        d.files = vec![pdf.clone(), hus.clone()];
        d.carried = vec![(hus, 7, 3), (pdf, 7, 1)];
        let got = |d: &Draft| message::body(&d.build(&me()).unwrap().raw);
        let b = got(&d);
        assert_eq!(b.pictures, [("p3@kuvert".to_string(), b"\x89PNG".to_vec())]);
        let files: Vec<_> = b.attachments.iter().map(|a| (a.name.as_str(), a.inline)).collect();
        assert_eq!(files, [("hus.png", true), ("avtal.pdf", false)]);
        assert!(b.page.links().iter().any(|l| l.0 == "https://a.example/x"));
        assert!(b.page.blocks.iter().any(|b| matches!(b, html::Block::Text { kind: html::Kind::Row(_), quote: 0, .. })), "{:?}", b.page);
        // A picture that is taken away is in neither place
        d.files.pop();
        let b = got(&d);
        assert!(b.pictures.is_empty() && b.attachments.len() == 1 && !d.html().contains("<img"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn leaving_a_list() {
        let d = Draft::leave("mailto:bort@lista.se,b@c.se?cc=chef@d.se&bcc=x@y.se&subject=Jag%20slutar&body=signoff%20x%0D%0AMer%20text")
            .unwrap();
        assert_eq!((d.to.as_str(), d.cc.as_str(), d.bcc.as_str()), ("bort@lista.se", "", ""));
        assert_eq!((d.subject.as_str(), d.body.as_str(), d.robot), ("Jag slutar", "signoff x", true));
        assert_eq!(Draft::leave("mailto:bort@lista.se").unwrap().subject, "unsubscribe");
        assert!(Draft::leave("mailto:?to=x").is_none());
    }

    #[test]
    fn links_to_addresses() {
        let d =
            Draft::from_mailto("mailto:a+b@c.se,d@e.se?subject=Hej%20du&body=Rad%0D%0Atv%C3%A5&cc=f@g.se&attach=/etc/passwd&X-Header=1")
                .unwrap();
        assert_eq!(
            (d.to.as_str(), d.subject.as_str(), d.body.as_str(), d.cc.as_str()),
            ("a+b@c.se,d@e.se", "Hej du", "Rad\ntvå", "f@g.se")
        );
        assert!(d.files.is_empty());
        assert_eq!(Draft::from_mailto("mailto:?subject=a%0D%0ABcc:%20x@y.se").unwrap().subject, "a  Bcc: x@y.se");
        assert!(Draft::from_mailto("https://a.se").is_none());
    }

    #[test]
    fn worth_a_second_look() {
        let mut d = Draft { to: "a@b.se".into(), subject: "x".into(), body: "Se bifogad fil".into(), ..Draft::default() };
        assert_eq!(d.doubts().len(), 1);
        d.body = "Hej".into();
        assert!(d.doubts().is_empty() && d.problem().is_none());
        assert_eq!(Draft { body: "Ses vi […]?".into(), ..d.clone() }.doubts().len(), 1);
        d.to = (0..20).map(|n| format!("a{n}@b.se,")).collect();
        assert_eq!(d.doubts().len(), 1);
        d.to = "a@b.se, trasig".into();
        assert!(d.problem().unwrap().contains("trasig"));
        assert!(Draft::default().is_empty() && Draft::default().problem().is_some());
    }

    #[test]
    fn a_message_in_a_message() {
        let send = |inner: &[u8]| {
            let p = files::temporary("Hej: du.eml", inner).unwrap();
            let d = Draft { to: "bo@b.se".into(), files: vec![p.clone()], ..Draft::default() };
            let b = d.build(&me()).unwrap();
            std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
            let body = crate::message::body(&b.raw);
            let raw = crate::message::attachment(&b.raw, body.attachments[0].index).unwrap();
            let same = crate::message::head(&raw).subject;
            let s = String::from_utf8_lossy(&b.raw).into_owned();
            let kind = s.split("message/rfc822").nth(1).map(|s| s.split("\r\n\r\n").next().unwrap().to_string());
            assert!(kind.as_ref().is_none_or(|k| k.contains("Content-Transfer-Encoding: 7bit")), "{kind:?}");
            (kind.is_some(), body.attachments.len(), same)
        };
        let long = format!("X-Long: {}\r\n", "a ".repeat(200));
        let plain = [long.as_bytes(), b"From: a@b.se\r\nSubject: Hej\r\nMIME-Version: 1.0\r\n\r\nText\r\n"].concat();
        assert_eq!(send(&plain), (true, 1, "Hej".to_string()));
        // That kind may not be sent in another form than it has
        assert_eq!(send("From: a@b.se\r\nSubject: Hej\r\n\r\nPå ön\r\n".as_bytes()), (false, 1, "Hej".to_string()));
        let whole = |raw: &[u8]| crate::message::attachment(raw, crate::message::WHOLE).unwrap();
        assert_eq!(whole(&plain), plain);
        let secret = b"BCC: x@y.se,\r\n\tz@y.se\r\nTo: bo@b.se\r\nresent-bcc: q@y.se\r\n\r\nBcc: i texten\r\n";
        assert_eq!(whole(secret), b"To: bo@b.se\r\n\r\nBcc: i texten\r\n");
    }

    #[test]
    fn gone_on_with_from_another_program() {
        let html = "To: bo@b.se, Eva, Kalle <kalle@c.se>\r\nSubject: Avtal\r\nContent-Type: text/html\r\n\r\n<h2>Hej</h2><p>Läs <a href=\"https://docs.example.com/d/a(b)\">avtalet</a> <b>nu </b>och <i>noga</i>.</p><ul><li>ett</ul><p><a href=\"https://a.example/\">https://a.example</a></p>";
        let d = Draft::from_server(html.as_bytes(), "x").unwrap();
        assert_eq!(d.body, "## Hej\n\nLäs [avtalet](https://docs.example.com/d/a%28b%29) **nu** och *noga*.\n\n- ett\n\nhttps://a.example");
        assert_eq!(d.to, "bo@b.se, Eva, Kalle <kalle@c.se>");
        assert!(d.problem().unwrap().contains("Eva"));
        let sent = markdown(&d.body, d.escaped);
        assert!(
            sent.contains("<a href=\"https://docs.example.com/d/a%28b%29\">avtalet</a> <strong>nu</strong> och <em>noga</em>"),
            "{sent}"
        );
        // The words are the same when it is sent
        for (page, bold) in [
            ("<p>2*3*4 och C:\\*mapp\\_x</p>", false),
            ("<p># 1 i listan</p><p>1. x</p><p>- y</p>", false),
            ("<p><b>Tid:</b>14.00</p>", false),
            ("<p><b>Tid</b> 2*3*4</p>", true),
            ("<p>Anna &lt;a@b.se&gt; [x](y)</p>", false),
            ("<p>&lt;b&gt; och &amp;amp;</p>", false),
            ("<p>Se <a href=\"https://a.se/x\">[1]</a> och <b>nu</b></p>", true),
        ] {
            let d = Draft::from_server(format!("Subject: x\r\nContent-Type: text/html\r\n\r\n{page}").as_bytes(), "x").unwrap();
            let sent = markdown(&d.body, d.escaped);
            let words = |h: &str| html::from_html(h).words(false, true);
            assert_eq!(words(&sent), words(page), "{} {sent}", d.body);
            assert_eq!(sent.contains("<strong>"), bold, "{sent}");
            if !page.contains("href") {
                assert_eq!(d.plain().trim().replace("**", ""), words(page));
            }
            assert_eq!(sent.contains("href=\"https://a.se/x\""), page.contains("href"), "{sent}");
        }
        // What is answered is not among what is written, and stays as it is
        let old =
            "<table><tr><td>Kaffe</td><td>45 kr</td></tr></table><p><a href='https://a.se/x'>Mer</a></p><hr><blockquote>Förr</blockquote>";
        let answer = format!(
            "<div>Hej <b>du</b></div><br><div class=gmail_quote><div class=gmail_attr>Den 1 jan skrev Eva &lt;eva@b.se&gt;:<br></div><blockquote class=gmail_quote style='margin:0'>{old}</blockquote></div>"
        );
        let raw = |h: &str| format!("Subject: Re: x\r\nIn-Reply-To: <1@b.se>\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{h}");
        let d = Draft::from_server(raw(&answer).as_bytes(), "x").unwrap();
        assert_eq!((d.body.as_str(), d.quote_head.as_str(), d.kind), ("Hej **du**", "Den 1 jan skrev Eva <eva@b.se>:", Kind::Reply));
        assert!(
            d.quote.starts_with("Kaffe  ·  45 kr") && d.quote_html.contains("<table") && d.quote_html.contains("https://a.se/x"),
            "{d:?}"
        );
        // And again, from what is sent
        let e = Draft::from_server(raw(&d.html()).as_bytes(), "x").unwrap();
        assert_eq!((&e.body, &e.quote_head, &e.quote), (&d.body, &d.quote_head, &d.quote));
        let d = Draft::from_server("Subject: Re: x\r\n\r\nHej\r\n\r\nOn 1 Jan Eva wrote:\r\n> Ett\r\n> två\r\n".as_bytes(), "x").unwrap();
        assert!(d.body == "Hej" && d.quote == "Ett\ntvå" && d.quote_html.is_empty() && d.plain().ends_with("> Ett\n> två\n"), "{d:?}");
        // The user's own words just above
        let d = Draft::from_server(
            "Subject: Re: x\r\n\r\nHej Anna!\r\n\r\nJag kommer.\r\nDen 1 maj 2026 skrev Anna:\r\n> Kommer du?".as_bytes(),
            "x",
        )
        .unwrap();
        assert_eq!(
            (d.body.as_str(), d.quote_head.as_str(), d.quote.as_str()),
            ("Hej Anna!\n\nJag kommer.", "Den 1 maj 2026 skrev Anna:", "Kommer du?")
        );
        let d = Draft::from_server(
            raw("<p>Hej!</p><div>Jag <b>kommer</b>.<br>Den 1 maj 2026 skrev Anna:</div><blockquote>Kommer du?</blockquote>").as_bytes(),
            "x",
        )
        .unwrap();
        assert_eq!(
            (d.body.as_str(), d.quote_head.as_str(), d.quote.as_str()),
            ("Hej!\n\nJag **kommer**.", "Den 1 maj 2026 skrev Anna:", "Kommer du?")
        );
        let d = Draft::from_server(
            raw("<p>Hej</p><div class=gmail_quote>Mina ord utan rubrik<blockquote>Kommer du?</blockquote></div>").as_bytes(),
            "x",
        )
        .unwrap();
        assert!(d.quote.is_empty() && d.body.contains("Mina ord"), "{d:?}");
        for own in [
            "Den 3 maj skrev jag så här till dig och du har inte svarat",
            "Den 3 maj kommer jag.<br>Tor 1 jan 2026 10:00 Eva Long<br>skrev:",
        ] {
            let d = Draft::from_server(raw(&format!("<p>Hej</p><p>{own}</p><blockquote>Kommer du?</blockquote>")).as_bytes(), "x").unwrap();
            assert!(d.quote.is_empty() && d.body.contains("Den 3 maj"), "{d:?}");
        }
        // Written after it, or between: all of it is written on
        let d = Draft::from_server(raw(&format!("{answer}<p>Efteråt</p>")).as_bytes(), "x").unwrap();
        assert!(d.quote.is_empty() && d.body.contains("Efteråt") && d.body.contains("Kaffe"), "{d:?}");
        // The links stay, also when it does not come out quite the same
        let nested = "<ol><li>ett<ol><li><a href=\"https://a.se/x\">två</a></li></ol></li><li>tre</li></ol>";
        let d = Draft::from_server(format!("Subject: x\r\nContent-Type: text/html\r\n\r\n{nested}").as_bytes(), "x").unwrap();
        assert!(d.body.contains("](https://a.se/x)"), "{}", d.body);
        // A backslash that the user writes is one
        for typed in [r"\\server\share\x", r"C:\_arkiv\#1", r"^\d+\.\d$", r"`a\_b`"] {
            let d = Draft { body: typed.into(), ..Draft::default() };
            assert_eq!(d.plain().trim(), typed);
            assert_eq!(html::from_html(&d.html()).words(false, true), typed.replace('`', ""));
        }
        // Not one that would lose its end, or that is locked
        let long = format!("Subject: x\r\nContent-Type: text/html\r\n\r\n{}", "<p>rad</p>".repeat(8000));
        assert!(Draft::from_server(long.as_bytes(), "x").is_err());
        let locked = "Subject: x\r\nContent-Type: multipart/encrypted; boundary=b\r\n\r\n--b\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--b--\r\n";
        assert!(Draft::from_server(locked.as_bytes(), "x").is_err());
        let many = format!("To: {}\r\n\r\nx", (0..600).map(|n| format!("a{n}@b.se")).collect::<Vec<_>>().join(",\r\n "));
        assert_eq!(parse_list(&Draft::from_server(many.as_bytes(), "x").unwrap().to).len(), 600);
    }
}
