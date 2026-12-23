//! What is worth knowing about a message before one believes it.

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use crate::address::Address;
use crate::message::{Attachment, Auth, Head};
use crate::{files, links, sv, tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Good,
    Info,
    Warn,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub level: Level,
    pub words: String,
    /// About where its links lead: none of them is opened without a question.
    pub link: bool,
}

/// What is known from before.
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// Nothing has come from this address before, nor been sent to it.
    pub first_time: bool,
    /// The user has written to it.
    pub written_to: bool,
    /// The domains that the user has written to.
    pub domains: Vec<String>,
}

/// Names that are often borrowed, with the domains that are really theirs.
const BRANDS: [(&str, &[&str]); 24] = [
    ("amazon", &["amazon.com", "amazon.se", "amazon.de", "amazon.co.uk"]),
    ("apple", &["apple.com", "icloud.com"]),
    ("avanza", &["avanza.se"]),
    ("bankid", &["bankid.com"]),
    ("dhl", &["dhl.com", "dhl.se"]),
    ("dropbox", &["dropbox.com", "dropboxmail.com"]),
    ("facebook", &["facebook.com", "facebookmail.com", "meta.com"]),
    ("forsakringskassan", &["forsakringskassan.se"]),
    ("google", &["google.com", "youtube.com", "gmail.com"]),
    ("handelsbanken", &["handelsbanken.se", "handelsbanken.com"]),
    ("instagram", &["instagram.com", "facebookmail.com"]),
    ("klarna", &["klarna.com", "klarna.se"]),
    ("kronofogden", &["kronofogden.se"]),
    ("linkedin", &["linkedin.com"]),
    ("microsoft", &["microsoft.com", "microsoftonline.com", "outlook.com", "live.com", "office.com"]),
    ("netflix", &["netflix.com"]),
    ("nordea", &["nordea.se", "nordea.com"]),
    ("paypal", &["paypal.com", "paypal.se"]),
    ("polisen", &["polisen.se"]),
    ("postnord", &["postnord.com", "postnord.se"]),
    ("skatteverket", &["skatteverket.se"]),
    ("spotify", &["spotify.com"]),
    ("swedbank", &["swedbank.se", "swedbank.com"]),
    ("swish", &["swish.nu", "getswish.se"]),
];

/// Letters that are taken for others made the same.
fn skeleton(s: &str) -> String {
    let s: String = s
        .to_lowercase()
        .chars()
        .map(|c| match c {
            // The wide ones that are used with Chinese and Japanese
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c).to_ascii_lowercase(),
            c => c,
        })
        .map(|c| match c {
            '0' | 'ö' | 'ó' | 'ø' | 'ô' | 'õ' | 'о' | 'ο' | 'օ' => 'o',
            '1' | 'i' | '|' | 'í' | 'ì' | 'ı' | 'і' | 'ι' | 'ӏ' => 'l',
            '3' | 'é' | 'è' | 'ê' | 'ë' | 'ė' | 'е' | 'ε' => 'e',
            '5' | 'ѕ' | 'ś' | 'š' => 's',
            'å' | 'ä' | 'á' | 'à' | 'â' | 'ã' | 'а' | 'α' => 'a',
            'в' | 'β' | 'ь' => 'b',
            'с' | 'ç' | 'ć' | 'č' => 'c',
            'ԁ' => 'd',
            'ɡ' | 'ց' => 'g',
            'н' | 'һ' => 'h',
            'ј' => 'j',
            'к' | 'κ' => 'k',
            'м' => 'm',
            'ո' | 'η' | 'ñ' | 'ń' => 'n',
            'р' | 'ρ' => 'p',
            'ԛ' => 'q',
            'т' | 'τ' => 't',
            'υ' | 'ս' | 'ü' | 'ú' | 'ù' => 'u',
            'ν' => 'v',
            'ԝ' | 'ω' => 'w',
            'х' | 'χ' => 'x',
            'у' | 'ý' | 'γ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            c => c,
        })
        .filter(|c| !matches!(c, '-' | '_' | ' ' | '.'))
        .collect();
    s.replace("rn", "m").replace("vv", "w")
}

/// Where anybody can have an address: there, only the whole of it says who.
const FOR_ALL: [&str; 26] = [
    "gmail.com",
    "googlemail.com",
    "outlook.com",
    "outlook.se",
    "hotmail.com",
    "hotmail.se",
    "live.com",
    "live.se",
    "msn.com",
    "yahoo.com",
    "yahoo.se",
    "icloud.com",
    "me.com",
    "mac.com",
    "proton.me",
    "protonmail.com",
    "pm.me",
    "tutanota.com",
    "gmx.com",
    "gmx.net",
    "mail.com",
    "aol.com",
    "telia.com",
    "spray.se",
    "bredband.net",
    "comhem.se",
];

fn same_sender(a: &Address, b: &Address) -> bool {
    let domain = links::owner(a.domain());
    if FOR_ALL.contains(&domain.as_str()) { a.is(&b.email) } else { links::same_owner(b.domain(), &domain) }
}

/// A word in more than one alphabet is written to look like another.
fn mixed(name: &str) -> bool {
    name.split(|c: char| !c.is_alphabetic())
        .any(|w| w.chars().any(|c| c.is_ascii_alphabetic()) && w.chars().filter(|c| links::is_foreign(*c)).count() > 0)
}

/// Whether one letter is added, gone, changed or has swapped places.
fn one_apart(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 || a == b {
        return false;
    }
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..], &b[start..]);
    let end = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[..a.len() - end], &b[..b.len() - end]);
    a.len().max(b.len()) == 1 || (a.len() == 2 && b.len() == 2 && a[0] == b[1] && a[1] == b[0])
}

fn label(domain: &str) -> &str {
    domain.split('.').next().unwrap_or_default()
}

/// A domain that is almost, but not quite, one that is known.
pub fn looks_like(domain: &str, known: &[String]) -> Option<String> {
    let own = links::owner(domain);
    let mine = known.iter().map(|d| links::owner(d));
    let theirs = BRANDS.iter().flat_map(|(_, d)| d.iter().map(|d| (*d).to_string()));
    let all: Vec<String> = mine.chain(theirs).collect();
    if own.is_empty() || all.contains(&own) {
        return None;
    }
    let bare = links::unicode(label(&own));
    all.into_iter().find(|k| {
        let l = label(k);
        l.len() >= 5 && bare != l && (skeleton(l) == skeleton(&bare) || (l.len() >= 6 && one_apart(l, &bare)))
    })
}

fn note(level: Level, words: impl Into<String>) -> Note {
    Note { level, words: words.into(), link: false }
}

/// Everything, the gravest first.
pub fn notes(head: &Head, known: &Known, found: &[(String, String)], files: &[Attachment]) -> Vec<Note> {
    let mut v = vec![];
    let domain = head.from.domain().to_lowercase();
    match head.auth {
        Auth::Pass => v.push(note(
            Level::Good,
            if sv() {
                format!("{} intygar att mejlet kommer därifrån.", links::owner(&domain))
            } else {
                format!("{} vouches for the message.", links::owner(&domain))
            },
        )),
        Auth::Fail => v.push(note(
            Level::Danger,
            if sv() {
                format!("Mejlet säger sig komma från {domain}, men det är inte {domain} som har skickat det.")
            } else {
                format!("The message says it is from {domain}, but {domain} did not send it.")
            },
        )),
        Auth::Doubt => v.push(note(
            Level::Warn,
            if sv() {
                format!("Servern som skickade mejlet får inte skicka för {domain}. Det kan vara vidarebefordrat, eller falskt.")
            } else {
                format!("The server that sent the message may not send for {domain}. It can be forwarded, or false.")
            },
        )),
        Auth::Unproven => v.push(note(
            Level::Info,
            if sv() {
                format!("Det går inte att bekräfta att mejlet kommer från {domain}.")
            } else {
                format!("It cannot be confirmed that the message is from {domain}.")
            },
        )),
        Auth::Unknown => {}
    }
    if head.from.domain().split('.').any(|l| links::is_lookalike(&l.to_lowercase())) || mixed(&head.from.name) {
        v.push(note(
            Level::Danger,
            tr(
                "Avsändaren är skriven med bokstäver från ett annat alfabet, som liknar våra.",
                "The sender is written with letters of another alphabet, that look like ours.",
            ),
        ));
    }
    // "anna@bank.se" <x@elsewhere.com>
    static ADDRESS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)[^\s<>()\[\]",;:'@]+@[^\s<>()\[\]",;:'@]+\.[a-z]{2,}"#).expect("a rule"));
    let said = ADDRESS.find(&head.from.name).map(|m| m.as_str());
    if let Some(s) = said.filter(|s| !links::same_owner(s.rsplit('@').next().unwrap_or_default(), &domain)) {
        v.push(note(
            Level::Danger,
            if sv() {
                format!("Namnet säger {s}, men avsändaren är {}.", head.from.email)
            } else {
                format!("The name says {s}, but the sender is {}.", head.from.email)
            },
        ));
    }
    let name = skeleton(&head.from.name);
    let brand = BRANDS.iter().find(|(b, _)| name.contains(&skeleton(b)));
    if !known.written_to {
        if let Some(k) = looks_like(&domain, &known.domains) {
            v.push(note(
                Level::Danger,
                if sv() {
                    format!("{domain} liknar {k}, men är något annat.")
                } else {
                    format!("{domain} looks like {k}, but is something else.")
                },
            ));
        } else if let Some((b, own)) = brand
            && !own.contains(&links::owner(&domain).as_str())
            && !domain.is_empty()
            // "Swedbank" from swedbank.lv, but not from swedbank-service.com
            && match skeleton(label(&links::owner(&domain))) {
                l if l == skeleton(b) => false,
                l if l.contains(&skeleton(b)) => head.from.name.split(|c: char| !c.is_alphanumeric()).any(|w| skeleton(w) == skeleton(b)),
                _ => true,
            }
        {
            let real = own[0];
            v.push(note(
                Level::Warn,
                if sv() {
                    format!("Avsändaren kallar sig {}, men skriver från {domain} och inte {real}.", head.from.name)
                } else {
                    format!("The sender goes by {}, but writes from {domain} and not {real}.", head.from.name)
                },
            ));
        }
    }
    let elsewhere = head.reply_to.iter().find(|r| !same_sender(&head.from, r));
    if let Some(r) = elsewhere
        // Newsletters often have another, and that is of no use to a thief
        // when it is known who sent it
        && !(head.unsubscribe.any() && head.auth == Auth::Pass)
    {
        v.push(note(
            Level::Warn,
            if sv() {
                format!("Svar går till en annan adress: {}", r.email)
            } else {
                format!("Answers go to another address: {}", r.email)
            },
        ));
    }
    let mut strange: Vec<String> = found
        .iter()
        .filter_map(|(href, words)| Some(links::doubts(&Url::parse(href).ok()?, words)))
        .flatten()
        .filter(links::Doubt::serious)
        .map(|d| d.words())
        .collect();
    strange.dedup();
    strange.truncate(2);
    v.extend(strange.into_iter().map(|w| Note { link: true, ..note(Level::Warn, w) }));
    if let Some(f) = files.iter().find(|f| files::risky(&f.name)) {
        v.push(note(
            Level::Danger,
            if sv() {
                format!("Bilagan {} är ett program eller kan starta ett. Kuvert öppnar den inte.", f.name)
            } else {
                format!("The attachment {} is a program or can start one. Kuvert does not open it.", f.name)
            },
        ));
    }
    if known.first_time && head.category == crate::message::Category::Main {
        v.push(note(Level::Info, tr("Första mejlet från den här avsändaren.", "The first message from this sender.")));
    }
    v.sort_by_key(|n| std::cmp::Reverse(n.level));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worst(name: &str, email: &str, known: &Known) -> Option<Level> {
        let h = Head { from: Address::new(name, email), ..Head::default() };
        notes(&h, known, &[], &[]).first().map(|n| n.level)
    }

    #[test]
    fn those_who_pretend() {
        let k = Known { domains: vec!["minfirma.se".into()], ..Known::default() };
        assert_eq!(worst("Anna", "anna@example.com", &k), None);
        assert_eq!(worst("info@swedbank.se", "x@evil.com", &k), Some(Level::Danger));
        assert_eq!(worst("Swedbank", "x@evil.com", &k), Some(Level::Warn));
        assert_eq!(worst("Swedbank", "x@swedbank.se", &k), None);
        assert_eq!(worst("Chef", "chef@minfirrna.se", &k), Some(Level::Danger));
        assert_eq!(worst("Chef", "chef@minfirma.se", &k), None);
        assert_eq!(worst("Bo", "bo@paypa1.com", &k), Some(Level::Danger));
        assert_eq!(worst("Bo", "bo@post.minfirma.se", &k), None);
        // Somebody that the user writes to is known
        assert_eq!(worst("Bo", "bo@paypa1.com", &Known { written_to: true, ..k }), None);
    }

    #[test]
    fn those_who_pretend_with_more_care() {
        let k = Known::default();
        for (name, email, level) in [
            ("info@swedbank.se:", "x@evil.com", Level::Danger),
            ("[info@swedbank.se]", "x@evil.com", Level::Danger),
            ("Swedbank Kundservice", "x@swedbank-kundservice.com", Level::Warn),
            // Cyrillic letters, in the name and in the domain
            ("Swеdbank", "x@evil.com", Level::Danger),
            ("Bo", "bo@рaypal.com", Level::Danger),
            ("Bo", "bo@xn--aypal-uye.com", Level::Danger),
            ("ＰａｙＰａｌ", "x@evil.com", Level::Warn),
            ("Bo", "bo@swedbänk.se", Level::Danger),
        ] {
            assert_eq!(worst(name, email, &k), Some(level), "{name} {email}");
        }
        for (name, email) in [("Иван Петров", "ivan@example.com"), ("Swedbank", "x@swedbank.lv"), ("Applebees", "x@applebees.com")]
        {
            assert_eq!(worst(name, email, &k), None, "{name} {email}");
        }
    }

    #[test]
    fn answers_that_go_elsewhere() {
        let warned = |from: &str, to: &str, list: bool, auth: Auth| {
            let mut h = Head { from: Address::new("", from), reply_to: vec![Address::new("", to)], auth, ..Head::default() };
            h.unsubscribe.web = list.then(|| "https://x.y".into());
            notes(&h, &Known::default(), &[], &[]).iter().any(|n| n.level == Level::Warn)
        };
        assert!(warned("anna@gmail.com", "anna.f@gmail.com", false, Auth::Pass) && warned("a@b.se", "a@c.se", true, Auth::Unknown));
        assert!(!warned("a@bosse.se", "c@mail.bosse.se", false, Auth::Pass) && !warned("a@b.se", "a@c.se", true, Auth::Pass));
    }

    #[test]
    fn one_letter() {
        assert!(one_apart("swedbank", "swedbnak") && one_apart("swedbank", "swedbankk") && one_apart("abcdef", "abxdef"));
        assert!(!one_apart("abc", "abc") && !one_apart("abcdef", "badcfe") && !one_apart("swedbank", "handelsbanken"));
    }

    #[test]
    fn links_files_and_answers() {
        let mut h = Head { from: Address::new("", "a@b.se"), auth: Auth::Fail, ..Head::default() };
        h.reply_to = vec![Address::new("", "x@y.com")];
        let file = Attachment { index: 0, name: "faktura.pdf.js".into(), mime: String::new(), size: 1, inline: false };
        let v = notes(&h, &Known { first_time: true, ..Known::default() }, &[("https://evil.com".into(), "www.nordea.se".into())], &[file]);
        let levels: Vec<Level> = v.iter().map(|n| n.level).collect();
        assert_eq!(levels, [Level::Danger, Level::Danger, Level::Warn, Level::Warn, Level::Info]);
    }
}
