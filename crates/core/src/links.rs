//! Where a link really goes, and what is strange about it.

use std::net::IpAddr;

use url::{Host, Url};

use crate::tr;

/// The part of a name that somebody owns: mail.example.co.uk -> example.co.uk.
pub fn owner(host: &str) -> String {
    let host = host.trim_end_matches('.').to_lowercase();
    psl::domain_str(&host).map_or(host.clone(), String::from)
}

pub fn same_owner(a: &str, b: &str) -> bool {
    !a.is_empty() && owner(a) == owner(b)
}

/// Only pages and addresses; never files, scripts or other programs.
pub fn allowed(href: &str) -> Option<Url> {
    let u = Url::parse(href.trim()).ok()?;
    let ok = match u.scheme() {
        "http" | "https" => u.host_str().is_some_and(|h| !h.is_empty()),
        "mailto" => true,
        _ => false,
    };
    ok.then_some(u)
}

/// What only tells who clicked.
fn is_tracking(key: &str) -> bool {
    let k = key.to_lowercase();
    k.starts_with("utm_")
        || matches!(
            k.as_str(),
            "fbclid"
                | "gclid"
                | "dclid"
                | "msclkid"
                | "mc_eid"
                | "mc_cid"
                | "igshid"
                | "_hsenc"
                | "_hsmi"
                | "mkt_tok"
                | "vero_id"
                | "oly_enc_id"
                | "oly_anon_id"
                | "yclid"
                | "wickedid"
        )
}

/// Without the parts that only follow the reader.
pub fn without_tracking(u: &Url) -> Url {
    if !u.query_pairs().any(|(k, _)| is_tracking(&k)) {
        return u.clone();
    }
    // The pieces as they are, so that a signed address stays signed
    let rest: Vec<&str> =
        u.query().unwrap_or_default().split('&').filter(|p| !is_tracking(p.split('=').next().unwrap_or_default())).collect();
    let mut u = u.clone();
    let q = rest.join("&");
    u.set_query(Some(q.as_str()).filter(|q| !q.is_empty()));
    u
}

/// The real address behind those that Outlook and Google wrap links in.
pub fn unwrapped(u: &Url) -> Option<Url> {
    let host = u.host_str()?;
    let key = if host.ends_with(".safelinks.protection.outlook.com") {
        "url"
    } else if matches!(host, "www.google.com" | "google.com") && u.path() == "/url" {
        "q"
    } else {
        return None;
    };
    let inner = u.query_pairs().find(|(k, _)| k == key)?.1.into_owned();
    allowed(&inner)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doubt {
    /// The words name another place than the link goes to.
    SaysOther(String),
    Number,
    /// Letters that look like others: аpple.com with a Cyrillic а.
    Lookalike,
    /// https://bank.se@elsewhere.com
    Login,
    Shortened,
    NotEncrypted,
}

impl Doubt {
    pub fn words(&self) -> String {
        match self {
            Self::SaysOther(d) if crate::sv() => format!("I texten står {d}, men länken går någon annanstans."),
            Self::SaysOther(d) => format!("The text says {d}, but the link goes somewhere else."),
            Self::Number => tr("Länken går till ett nummer i stället för ett namn.", "The link goes to a number instead of a name.").into(),
            Self::Lookalike => tr("Adressen har bokstäver som liknar andra.", "The address has letters that look like others.").into(),
            Self::Login => tr(
                "Adressen är skriven så att den ser ut att gå till en annan plats.",
                "The address is written to look like another place.",
            )
            .into(),
            Self::Shortened => {
                tr("Länken är förkortad, så det syns inte vart den går.", "The link is shortened, so where it goes does not show.").into()
            }
            Self::NotEncrypted => tr("Sidan är inte krypterad.", "The page is not encrypted.").into(),
        }
    }

    /// Worth stopping for, rather than only telling.
    pub fn serious(&self) -> bool {
        !matches!(self, Self::Shortened | Self::NotEncrypted)
    }
}

const SHORT: [&str; 12] =
    ["bit.ly", "t.co", "tinyurl.com", "goo.gl", "ow.ly", "is.gd", "buff.ly", "rebrand.ly", "cutt.ly", "shorturl.at", "t.ly", "rb.gy"];

/// A place named in the words of a link, if there is something like an
/// address among them.
fn place_in(words: &str) -> Option<String> {
    // Endings of files that are also those of countries
    const FILES: [&str; 11] = ["md", "rs", "py", "sh", "pl", "cc", "zip", "mov", "so", "ps", "ai"];
    let words = &words[..words.floor_char_boundary(2000)];
    let alone = words.split_whitespace().count() == 1;
    words.split_whitespace().find_map(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '/');
        if w.contains('@') || w.len() > 300 {
            return None;
        }
        let sure = w.contains("://") || w.to_lowercase().starts_with("www.");
        let u = if w.contains("://") { Url::parse(w).ok()? } else { Url::parse(&format!("https://{w}")).ok()? };
        let host = u.host_str()?.to_string();
        let said = w.split('/').next().unwrap_or_default();
        let end = said.rsplit('.').next().unwrap_or_default();
        // "Hej.Nu" is a sentence, not a place: there must be a known ending
        let known = psl::suffix(host.as_bytes()).is_some_and(|s| s.is_known());
        let likely = sure || (!FILES.contains(&end) && (alone || !end.starts_with(char::is_uppercase)));
        (known && likely && host.contains('.') && psl::domain_str(&host).is_some()).then_some(host)
    })
}

pub fn doubts(href: &Url, words: &str) -> Vec<Doubt> {
    let mut v = vec![];
    if href.scheme() == "mailto" {
        return v;
    }
    let real = unwrapped(href);
    let u = real.as_ref().unwrap_or(href);
    let host = u.host_str().unwrap_or_default();
    if let Some(said) = place_in(words)
        && !same_owner(&said, host)
    {
        v.push(Doubt::SaysOther(owner(&said)));
    }
    match u.host() {
        Some(Host::Ipv4(_) | Host::Ipv6(_)) => v.push(Doubt::Number),
        Some(Host::Domain(d)) if is_lookalike(d) => v.push(Doubt::Lookalike),
        _ => {}
    }
    if !u.username().is_empty() || u.password().is_some() {
        v.push(Doubt::Login);
    }
    if SHORT.contains(&owner(host).as_str()) {
        v.push(Doubt::Shortened);
    }
    if u.scheme() == "http" {
        v.push(Doubt::NotEncrypted);
    }
    v
}

/// With its letters instead of the code for them: xn--rksmrgs-5wao1o.se.
pub fn unicode(host: &str) -> String {
    let one = |l: &str| l.to_lowercase().strip_prefix("xn--").and_then(punycode).unwrap_or_else(|| l.to_lowercase());
    host.split('.').map(one).collect::<Vec<_>>().join(".")
}

/// Greek, Cyrillic, Armenian, Cherokee and phonetic letters.
pub fn is_foreign(c: char) -> bool {
    matches!(c, '\u{0250}'..='\u{02AF}' | '\u{0370}'..='\u{058F}' | '\u{13A0}'..='\u{13FF}' | '\u{1D00}'..='\u{1DBF}')
}

/// Whether a name mixes alphabets, or is all in letters that pass for Latin.
pub fn is_lookalike(host: &str) -> bool {
    host.split('.').any(|label| {
        let s = match label.strip_prefix("xn--") {
            Some(code) => match punycode(code) {
                Some(s) => s,
                None => return true,
            },
            None => label.to_lowercase(),
        };
        let latin = s.chars().any(|c| c.is_ascii_alphabetic());
        let other = s.chars().any(is_foreign);
        let passes = s.chars().all(|c| "асеорхуѕіјһԁԛԝӏɡοαν-0123456789".contains(c));
        (latin && other) || (other && passes)
    })
}

/// RFC 3492, only this way.
fn punycode(input: &str) -> Option<String> {
    let (mut out, rest): (Vec<char>, &str) = match input.rsplit_once('-') {
        Some((basic, rest)) => (basic.chars().collect(), rest),
        None => (vec![], input),
    };
    let (mut n, mut i, mut bias) = (128_u32, 0_u32, 72_u32);
    let mut digits = rest.bytes().peekable();
    let mut first = true;
    while digits.peek().is_some() {
        let (old, mut w, mut k) = (i, 1_u32, 36_u32);
        loop {
            let d = match digits.next()? {
                c @ b'a'..=b'z' => u32::from(c - b'a'),
                c @ b'A'..=b'Z' => u32::from(c - b'A'),
                c @ b'0'..=b'9' => u32::from(c - b'0') + 26,
                _ => return None,
            };
            i = i.checked_add(d.checked_mul(w)?)?;
            let t = k.saturating_sub(bias).clamp(1, 26);
            if d < t {
                break;
            }
            w = w.checked_mul(36 - t)?;
            k += 36;
        }
        let len = u32::try_from(out.len()).ok()? + 1;
        let mut delta = if first { (i - old) / 700 } else { (i - old) / 2 };
        first = false;
        delta += delta / len;
        let mut k = 0;
        while delta > 455 {
            delta /= 35;
            k += 36;
        }
        bias = k + 36 * delta / (delta + 38);
        n = n.checked_add(i / len)?;
        i %= len;
        out.insert(i as usize, char::from_u32(n)?);
        i += 1;
    }
    Some(out.into_iter().collect())
}

/// Not on this computer, nor in the home or the office: a letter must not
/// get Kuvert to knock on the router.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let [x, y, z, _] = a.octets();
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_broadcast()
                || a.is_documentation()
                || a.is_multicast()
                || x == 0
                || x >= 240
                || (x == 100 && (64..128).contains(&y))
                || (x == 192 && y == 0 && z == 0)
                || (x == 198 && (y == 18 || y == 19)))
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4() {
                return is_public(v4.into());
            }
            let s = a.segments();
            // 64:ff9b::/96 and 2002::/16 carry an IPv4 address within
            let inner = match s[0] {
                0x64 if s[1] == 0xff9b => Some([s[6], s[7]]),
                0x2002 => Some([s[1], s[2]]),
                _ => None,
            };
            if let Some([h, l]) = inner {
                let ([a, b], [c, d]) = (h.to_be_bytes(), l.to_be_bytes());
                return is_public(IpAddr::V4([a, b, c, d].into()));
            }
            s[0] & 0xe000 == 0x2000 && !(s[0] == 0x2001 && s[1] == 0x0db8)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn only_pages() {
        assert!(allowed("https://a.se/x").is_some() && allowed("mailto:a@b.se").is_some());
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "data:text/html,x", "vbscript:x", "smb://x/y", "/rel", "steam://run/1"] {
            assert!(allowed(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn what_is_strange() {
        let d = |href: &str, words: &str| doubts(&u(href), words);
        assert!(d("https://www.swedbank.se/logga-in", "swedbank.se").is_empty());
        assert!(d("https://example.com/", "Läs mer").is_empty());
        assert!(d("https://example.com/", "Hej.nudå").is_empty());
        assert_eq!(d("https://evil.com/", "https://www.swedbank.se/x"), [Doubt::SaysOther("swedbank.se".into())]);
        assert_eq!(d("https://evil.com/", "Logga in på www.swedbank.se nu"), [Doubt::SaysOther("swedbank.se".into())]);
        assert_eq!(d("https://evil.com/", "Logga in på swedbank.se."), [Doubt::SaysOther("swedbank.se".into())]);
        assert!(d("https://github.com/x", "src/main.rs").is_empty() && d("https://github.com/x", "README.md").is_empty());
        assert!(d("https://example.com/", "Det är klart.Se mer").is_empty());
        assert_eq!(d("https://1.2.3.4/", "x"), [Doubt::Number]);
        assert_eq!(d("https://xn--pple-43d.com/", "x"), [Doubt::Lookalike]);
        assert!(d("https://xn--rksmrgs-5wao1o.se/", "räksmörgås").is_empty());
        assert_eq!(d("https://bank.se@evil.com/", "x"), [Doubt::Login]);
        assert_eq!(d("http://a.se/", "x"), [Doubt::NotEncrypted]);
        assert_eq!(d("https://bit.ly/x", "x"), [Doubt::Shortened]);
        // A link that Outlook has wrapped is judged by where it leads
        let safe = "https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2Fwww.swedbank.se%2Fx&data=1";
        assert!(d(safe, "www.swedbank.se").is_empty());
    }

    #[test]
    fn letters() {
        assert_eq!(punycode("rksmrgs-5wao1o").as_deref(), Some("räksmörgås"));
        assert_eq!(punycode("pple-43d").as_deref(), Some("аpple"));
        assert!(punycode("99999999999").is_none());
        // paypal, all Cyrillic look-alikes
        assert!(is_lookalike("xn--80ak6aa92e.com"));
    }

    #[test]
    fn tracking() {
        assert_eq!(without_tracking(&u("https://a.se/x?id=1&utm_source=b&fbclid=c")).as_str(), "https://a.se/x?id=1");
        assert_eq!(without_tracking(&u("https://a.se/?utm_source=b")).as_str(), "https://a.se/");
        assert_eq!(without_tracking(&u("https://a.se/?a=%20+b")).as_str(), "https://a.se/?a=%20+b");
    }

    #[test]
    fn owners() {
        assert_eq!(owner("Mail.Example.co.uk"), "example.co.uk");
        assert!(same_owner("a.example.com", "example.com") && !same_owner("a.github.io", "b.github.io") && !same_owner("", ""));
    }

    #[test]
    fn places_to_stay_away_from() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "2002:a00:1::",
            "224.0.0.1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "2606:4700:4700::1111", "::ffff:1.1.1.1"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }
}
