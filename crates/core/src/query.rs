//! What is written in the search field: words, and what the popular mail
//! programs have taught people to write, such as from:anna has:attachment.

use crate::when;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub words: Vec<String>,
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub subject: Vec<String>,
    pub files: bool,
    /// Some(true): only the unread.
    pub unread: Option<bool>,
    pub starred: bool,
    pub after: Option<i64>,
    pub before: Option<i64>,
}

/// Apart at spaces that are not within quotes.
fn pieces(s: &str) -> Vec<String> {
    let (mut v, mut p, mut quoted) = (vec![], String::new(), false);
    for c in s.chars() {
        match c {
            '"' | '”' | '“' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !p.is_empty() {
                    v.push(std::mem::take(&mut p));
                }
            }
            c => p.push(c),
        }
    }
    if !p.is_empty() {
        v.push(p);
    }
    v
}

impl Query {
    pub fn parse(s: &str) -> Self {
        let mut q = Self::default();
        for p in pieces(s) {
            let (k, v) = p.split_once(':').unwrap_or(("", &p));
            let (key, value) = (k.to_lowercase(), v.to_lowercase());
            if value.trim().is_empty() {
                continue;
            }
            match (key.as_str(), value.as_str()) {
                ("från" | "from", _) => q.from.push(v.into()),
                ("till" | "to", _) => q.to.push(v.into()),
                ("ämne" | "subject", _) => q.subject.push(v.into()),
                ("har" | "has", "bilaga" | "bilagor" | "fil" | "attachment" | "file") => q.files = true,
                ("är" | "is", "oläst" | "olästa" | "unread") => q.unread = Some(true),
                ("är" | "is", "läst" | "lästa" | "read") => q.unread = Some(false),
                ("är" | "is", "stjärnmärkt" | "stjärnmärkta" | "starred" | "viktigt") => q.starred = true,
                ("efter" | "after", d) if when::parse_day(d).is_some() => q.after = when::parse_day(d),
                ("före" | "before" | "innan", d) if when::parse_day(d).is_some() => q.before = when::parse_day(d),
                _ => q.words.push(p),
            }
        }
        q
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// For the full text table with the columns people_from, people_to,
    /// subject and body. Everything is in quotes, so nothing in it is taken
    /// for the language of FTS5.
    pub fn fts(&self) -> Option<String> {
        let mut v = vec![];
        let mut add = |column: &str, words: &[String]| {
            for w in words {
                // One word for each piece: "anna@b.se" is three to the table
                let w: Vec<&str> = w.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
                if !w.is_empty() {
                    v.push(format!("{column}\"{}\"*", w.join(" ")));
                }
            }
        };
        add("", &self.words);
        add("people_from:", &self.from);
        add("people_to:", &self.to);
        add("subject:", &self.subject);
        (!v.is_empty()).then(|| v.join(" AND "))
    }

    /// The same for the mail server. Each word with other letters than ASCII
    /// ends one part with how long it is, and begins the next.
    pub fn imap(&self) -> Vec<String> {
        let mut parts = vec![String::new()];
        let mut add = |s: &str, word: Option<&str>| {
            let last = parts.last_mut().expect("never empty");
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(s);
            let Some(w) = word else { return };
            let w: String = w.chars().filter(|c| !c.is_control()).collect();
            if w.is_ascii() {
                last.push_str(&format!(" \"{}\"", w.replace('\\', "\\\\").replace('"', "\\\"")));
            } else {
                last.push_str(&format!(" {{{}}}", w.len()));
                parts.push(w);
            }
        };
        for (k, words) in [("TEXT", &self.words), ("FROM", &self.from), ("TO", &self.to), ("SUBJECT", &self.subject)] {
            words.iter().for_each(|w| add(k, Some(w)));
        }
        match self.unread {
            Some(true) => add("UNSEEN", None),
            Some(false) => add("SEEN", None),
            None => {}
        }
        if self.starred {
            add("FLAGGED", None);
        }
        if let Some(t) = self.after {
            add(&format!("SINCE {}", when::imap_day(t)), None);
        }
        if let Some(t) = self.before {
            add(&format!("BEFORE {}", when::imap_day(t)), None);
        }
        if parts == [""] {
            parts[0].push_str("ALL");
        }
        parts
    }

    /// For a server that only knows ASCII, as Outlook's: the longest piece of
    /// each word that it can look for. That finds more than what was asked
    /// for, and the rest is told apart here. None when nothing is left.
    pub fn plain(&self) -> Option<Self> {
        let less = |words: &[String]| -> Vec<String> {
            words
                .iter()
                .filter_map(|w| w.split(|c: char| !c.is_ascii()).max_by_key(|p| p.len()).filter(|p| p.trim().len() > 2).map(String::from))
                .collect()
        };
        let q = Self { words: less(&self.words), from: less(&self.from), to: less(&self.to), subject: less(&self.subject), ..self.clone() };
        [&q.words, &q.from, &q.to, &q.subject].iter().any(|v| !v.is_empty()).then_some(q)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_can_be_written() {
        let q = Query::parse("möte från:anna@b.se \"god jul\" har:bilaga is:unread efter:2026-01-01 http://a.se");
        assert_eq!(q.words, ["möte", "god jul", "http://a.se"]);
        assert_eq!((q.from[0].as_str(), q.files, q.unread, q.after.is_some()), ("anna@b.se", true, Some(true), true));
        assert_eq!(Query::parse("före:igår").words, ["före:igår"]);
        assert!(Query::parse("  \" ").is_empty());
    }

    #[test]
    fn nothing_gets_out_of_the_quotes() {
        let q = Query::parse("a\"b OR* NEAR( från:x{} ämne:hej-då");
        assert_eq!(q.fts().unwrap(), "\"ab OR NEAR från x ämne hej då\"*");
        assert_eq!(Query::parse("ämne:hej-då").fts().unwrap(), "subject:\"hej då\"*");
        assert!(Query::parse("***").fts().is_none());
        assert_eq!(Query::parse("a\\ är:oläst").imap(), ["TEXT \"a\\\\\" UNSEEN"]);
        assert_eq!(Query::parse("möte ab från:åsa är:läst").imap(), ["TEXT {5}", "möte TEXT \"ab\" FROM {4}", "åsa SEEN"]);
        assert_eq!(Query::parse("har:bilaga").imap(), ["ALL"]);
        assert!(!Query::parse("a\r\nb:x").imap().concat().contains('\n'));
        assert_eq!(Query::parse("segelbåten möte").plain().unwrap().imap(), ["TEXT \"segelb\""]);
        assert!(Query::parse("möte").plain().is_none());
    }
}
