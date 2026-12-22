//! What is worth knowing about a message before one believes it.

use url::Url;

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
            '0' => 'o',
            '1' | 'i' | '|' => 'l',
            '3' => 'e',
            '5' => 's',
            'å' | 'ä' | 'á' | 'à' => 'a',
            'ö' | 'ó' | 'ø' => 'o',
            'é' | 'è' => 'e',
            c => c,
        })
        .filter(|c| !matches!(c, '-' | '_' | ' ' | '.'))
        .collect();
    s.replace("rn", "m").replace("vv", "w")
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
    let bare = label(&own).to_string();
    all.into_iter().find(|k| {
        let l = label(k);
        l.len() >= 5 && bare != l && (skeleton(l) == skeleton(&bare) || (l.len() >= 6 && one_apart(l, &bare)))
    })
}

fn note(level: Level, words: impl Into<String>) -> Note {
    Note { level, words: words.into() }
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
        Auth::Unknown => {}
    }
    // "anna@bank.se" <x@elsewhere.com>
    let said = head.from.name.split([' ', '(', ')', '<', '>', ',']).find(|w| crate::address::valid(w));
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
            // "Swedbank" from swedbank.lv, or a person at a firm's list
            && !skeleton(label(&links::owner(&domain))).contains(&skeleton(b))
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
    let elsewhere = head.reply_to.iter().find(|r| !links::same_owner(r.domain(), &domain));
    if let Some(r) = elsewhere
        && !head.unsubscribe.any()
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
    v.extend(strange.into_iter().map(|w| note(Level::Warn, w)));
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
    use crate::address::Address;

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
