//! Addresses, and words from strangers made safe to show.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Address {
    pub name: String,
    pub email: String,
}

impl Address {
    pub fn new(name: &str, email: &str) -> Self {
        let name = clean(name);
        let name = name.trim_matches(['"', '\'', ' ']);
        let email = clean(email).trim().to_string();
        Self { name: if name.eq_ignore_ascii_case(&email) { String::new() } else { name.into() }, email }
    }

    /// The name if there is one.
    pub fn short(&self) -> &str {
        if self.name.is_empty() { &self.email } else { &self.name }
    }

    pub fn domain(&self) -> &str {
        self.email.rsplit_once('@').map_or("", |(_, d)| d)
    }

    /// As it is written in a field: Anna Ek <anna@example.com>.
    pub fn full(&self) -> String {
        match (self.name.as_str(), self.name.contains([',', ';', '<', '>', '"', '@'])) {
            ("", _) => self.email.clone(),
            (n, true) => format!("\"{}\" <{}>", n.replace(['"', '\\'], ""), self.email),
            (n, false) => format!("{n} <{}>", self.email),
        }
    }

    pub fn is(&self, email: &str) -> bool {
        self.email.eq_ignore_ascii_case(email)
    }
}

/// Without control characters, line breaks and marks that turn the direction
/// of the text around: "exe.fdp" must not be shown as "pdf.exe".
pub fn clean(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\t' | '\n' | '\r' | '\u{2028}' | '\u{2029}' => Some(' '),
            c if c.is_control() || is_trick(c) => None,
            c => Some(c),
        })
        .collect()
}

/// Seen by nobody: marks for direction, and spaces without width.
pub fn is_trick(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
        | '\u{200B}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}' | '\u{034F}' | '\u{180E}' | '\u{E0000}'..='\u{E007F}')
}

/// Good enough to send to, and nothing that could be taken for a header or
/// a command.
pub fn valid(e: &str) -> bool {
    let Some((local, domain)) = e.rsplit_once('@') else { return false };
    let bad = |c: char| c.is_whitespace() || c.is_control() || is_trick(c) || "<>()[]\\,;:\"".contains(c);
    !local.is_empty()
        && local.len() <= 64
        && domain.len() <= 253
        && !e.contains(bad)
        && !local.contains('@')
        && domain.split('.').count() > 1
        && domain.split('.').all(|p| !p.is_empty() && p.len() <= 63 && !p.starts_with('-') && !p.ends_with('-'))
}

/// What is written in a field, apart at commas and semicolons that are not
/// within quotes.
pub fn parse_list(s: &str) -> Vec<Address> {
    let (mut v, mut part, mut quoted) = (vec![], String::new(), false);
    for c in s.chars().chain([',']) {
        match c {
            '"' => {
                quoted = !quoted;
                part.push(c);
            }
            ',' | ';' if !quoted => {
                let p = std::mem::take(&mut part);
                let p = p.trim();
                if p.is_empty() {
                    continue;
                }
                v.push(match (p.rfind('<'), p.ends_with('>')) {
                    (Some(i), true) => Address::new(&p[..i], &p[i + 1..p.len() - 1]),
                    _ => Address::new("", p),
                });
            }
            c => part.push(c),
        }
    }
    if !part.trim().is_empty() {
        // A quote that never ended
        v.push(Address::new("", part.trim_end_matches(',')));
    }
    v
}

pub fn write_list(v: &[Address]) -> String {
    v.iter().map(Address::full).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists() {
        let v = parse_list("Anna Ek <anna@example.com>; \"Berg, Bo\" <bo@b.se>, c@d.se,, ");
        assert_eq!(v.len(), 3);
        assert_eq!((v[1].name.as_str(), v[1].email.as_str()), ("Berg, Bo", "bo@b.se"));
        assert_eq!(parse_list(&write_list(&v)), v);
        assert_eq!(parse_list("\"trasig <a@b.se>").len(), 1);
        assert!(parse_list("").is_empty());
    }

    #[test]
    fn what_can_be_sent_to() {
        for good in ["a@b.se", "a.b+c@d-e.co.uk", "åsa@exempel.se"] {
            assert!(valid(good), "{good}");
        }
        for bad in ["", "a", "a@b", "@b.se", "a@b..se", "a b@c.se", "a@b.se\r\nBcc: x@y.se", "<a@b.se>", "a@-b.se", "a@b@c.se"] {
            assert!(!valid(bad), "{bad:?}");
        }
    }

    #[test]
    fn tricks_are_gone() {
        assert_eq!(clean("faktura\u{202E}fdp.exe\r\nX"), "fakturafdp.exe  X");
        assert_eq!(Address::new("a@b.se", "a@b.se").name, "");
    }
}
