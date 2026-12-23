//! What is written in the search field: words, and what the popular mail
//! programs have taught people to write, such as from:anna has:attachment.

use crate::store::Role;
use crate::when;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub words: Vec<String>,
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub subject: Vec<String>,
    /// Those it is from or to.
    pub with: Vec<String>,
    /// What must not be there, with the column it is about, if any.
    pub not: Vec<(Column, String)>,
    /// Some(true): only those with files.
    pub files: Option<bool>,
    pub unread: Option<bool>,
    pub starred: Option<bool>,
    /// From those that the user cares most about.
    pub dear: Option<bool>,
    pub place: Option<Role>,
    pub outside: Vec<Role>,
    /// In bytes.
    pub larger: Option<u64>,
    pub smaller: Option<u64>,
    pub after: Option<i64>,
    pub before: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Any,
    From,
    To,
    Subject,
    With,
}

fn place(s: &str) -> Option<Role> {
    Some(match s {
        "inkorgen" | "inkorg" | "inbox" => Role::Inbox,
        "skickat" | "sent" => Role::Sent,
        "arkivet" | "arkiv" | "archive" => Role::Archive,
        "skräpposten" | "skräppost" | "spam" | "junk" => Role::Junk,
        "papperskorgen" | "trash" => Role::Trash,
        _ => return None,
    })
}

impl Column {
    fn fts(self) -> &'static str {
        ["", "people_from:", "people_to:", "subject:", "{people_from people_to}:"][self as usize]
    }

    /// With `OR` first when it is to be in either of two places.
    fn imap(self) -> &'static [&'static str] {
        [&["TEXT"][..], &["FROM"], &["TO"], &["SUBJECT"], &["OR FROM", "TO"]][self as usize]
    }
}

/// "5M" or "300k".
fn size(s: &str) -> Option<u64> {
    let s = s.trim_end_matches('b');
    let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let unit = match unit {
        "" => 1,
        "k" => 1000,
        "m" => 1_000_000,
        _ => return None,
    };
    n.parse::<u64>().ok()?.checked_mul(unit).filter(|n| *n <= u64::from(u32::MAX))
}

/// One word for each piece: "anna@b.se" is three to the table.
fn phrase(column: Column, w: &str) -> Option<String> {
    let w: Vec<&str> = w.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    (!w.is_empty()).then(|| format!("{}\"{}\"*", column.fts(), w.join(" ")))
}

/// Apart at spaces that are not within quotes. With "-" first it is about what
/// is not to be found: true.
fn pieces(s: &str) -> Vec<(bool, String)> {
    let (mut v, mut p, mut quoted, mut not) = (vec![], String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' | '”' | '“' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !p.is_empty() {
                    v.push((not, std::mem::take(&mut p)));
                }
                not = false;
            }
            '-' if p.is_empty() && !quoted && !not => not = true,
            c => p.push(c),
        }
    }
    if !p.is_empty() {
        v.push((not, p));
    }
    v
}

/// Whether a piece with such a beginning is there: "efter:" or "har:bilaga".
pub fn has(text: &str, start: &str) -> bool {
    text.split_whitespace().any(|w| w.to_lowercase().starts_with(start))
}

/// The same search with that piece, or without if it was there. There is room
/// for more at the end.
pub fn toggled(text: &str, start: &str, piece: &str) -> String {
    let there = has(text, start);
    let mut v: Vec<&str> = text.split_whitespace().filter(|w| !there || !w.to_lowercase().starts_with(start)).collect();
    if !there {
        v.push(piece);
    }
    if v.is_empty() { String::new() } else { v.join(" ") + " " }
}

/// The last word, if it can be the beginning of a name.
pub fn begun(text: &str) -> Option<&str> {
    let w = text.split_whitespace().last().filter(|_| !text.ends_with(char::is_whitespace))?;
    (w.chars().count() > 1 && w.chars().all(char::is_alphabetic)).then_some(w)
}

impl Query {
    pub fn parse(s: &str) -> Self {
        let mut q = Self::default();
        for (not, p) in pieces(s) {
            let (k, v) = p.split_once(':').unwrap_or(("", &p));
            let (key, value) = (k.to_lowercase(), v.to_lowercase());
            if value.trim().is_empty() {
                continue;
            }
            let mut add = |column, words: &str| {
                let to = match column {
                    _ if not => return q.not.push((column, words.into())),
                    Column::Any => &mut q.words,
                    Column::From => &mut q.from,
                    Column::To => &mut q.to,
                    Column::Subject => &mut q.subject,
                    Column::With => &mut q.with,
                };
                to.push(words.into());
            };
            match (key.as_str(), value.as_str()) {
                ("från" | "from", _) => add(Column::From, v),
                ("till" | "to", _) => add(Column::To, v),
                ("med" | "with", _) => add(Column::With, v),
                ("ämne" | "subject", _) => add(Column::Subject, v),
                ("har" | "has", "bilaga" | "bilagor" | "fil" | "filer" | "attachment" | "file") => q.files = Some(!not),
                ("är" | "is", "oläst" | "olästa" | "unread") => q.unread = Some(!not),
                ("är" | "is", "läst" | "lästa" | "read") => q.unread = Some(not),
                ("är" | "is", "stjärnmärkt" | "stjärnmärkta" | "starred" | "viktigt") => q.starred = Some(!not),
                ("är" | "is", "favorit" | "favoriter" | "favourite" | "favorite") => q.dear = Some(!not),
                ("efter" | "after", d) if when::parse_day(d).is_some() => {
                    *(if not { &mut q.before } else { &mut q.after }) = when::parse_day(d)
                }
                ("före" | "before" | "innan", d) if when::parse_day(d).is_some() => {
                    *(if not { &mut q.after } else { &mut q.before }) = when::parse_day(d);
                }
                ("nyare" | "newer" | "newer_than", d) if when::days_ago(d).is_some() => {
                    *(if not { &mut q.before } else { &mut q.after }) = when::days_ago(d);
                }
                ("äldre" | "older" | "older_than", d) if when::days_ago(d).is_some() => {
                    *(if not { &mut q.after } else { &mut q.before }) = when::days_ago(d);
                }
                ("större" | "larger", n) if size(n).is_some() => *(if not { &mut q.smaller } else { &mut q.larger }) = size(n),
                ("mindre" | "smaller", n) if size(n).is_some() => *(if not { &mut q.larger } else { &mut q.smaller }) = size(n),
                ("i" | "in", r) if place(r).is_some() => {
                    if not {
                        q.outside.extend(place(r));
                    } else {
                        q.place = place(r);
                    }
                }
                _ => add(Column::Any, &p),
            }
        }
        q
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn columns(&self) -> [(Column, &Vec<String>); 5] {
        [
            (Column::Any, &self.words),
            (Column::From, &self.from),
            (Column::To, &self.to),
            (Column::Subject, &self.subject),
            (Column::With, &self.with),
        ]
    }

    /// For the full text table with the columns people_from, people_to,
    /// subject and body. Everything is in quotes, so nothing in it is taken
    /// for the language of FTS5.
    pub fn fts(&self) -> Option<String> {
        let v: Vec<String> = self.columns().into_iter().flat_map(|(c, words)| words.iter().filter_map(move |w| phrase(c, w))).collect();
        (!v.is_empty()).then(|| v.join(" AND "))
    }

    /// The same for those that are not to be shown.
    pub fn fts_not(&self) -> Option<String> {
        let v: Vec<String> = self.not.iter().filter_map(|(c, w)| phrase(*c, w)).collect();
        (!v.is_empty()).then(|| v.join(" OR "))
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
        for (c, words) in self.columns() {
            for w in words {
                c.imap().iter().for_each(|k| add(k, Some(w)));
            }
        }
        for (c, w) in &self.not {
            add("NOT", None);
            c.imap().iter().for_each(|k| add(k, Some(w)));
        }
        match self.unread {
            Some(true) => add("UNSEEN", None),
            Some(false) => add("SEEN", None),
            None => {}
        }
        if let Some(is) = self.starred {
            add(if is { "FLAGGED" } else { "UNFLAGGED" }, None);
        }
        if let Some(n) = self.larger {
            add(&format!("LARGER {n}"), None);
        }
        if let Some(n) = self.smaller {
            add(&format!("SMALLER {n}"), None);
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
        // What is not to be there cannot be cut: that would hide too much
        let not = self.not.iter().filter(|(_, w)| w.is_ascii()).cloned().collect();
        let q = Self {
            not,
            words: less(&self.words),
            from: less(&self.from),
            to: less(&self.to),
            subject: less(&self.subject),
            with: less(&self.with),
            ..self.clone()
        };
        q.columns().iter().any(|(_, v)| !v.is_empty()).then_some(q)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_on_and_off() {
        assert_eq!(toggled("faktura", "har:bilaga", "har:bilaga"), "faktura har:bilaga ");
        assert_eq!(toggled("faktura Har:bilaga ", "har:bilaga", "har:bilaga"), "faktura ");
        assert_eq!(toggled("a efter:2026-01-01 b", "efter:", "efter:2026-02-02"), "a b ");
        assert_eq!(toggled("är:oläst", "är:oläst", "är:oläst"), "");
        assert_eq!(begun("faktura från li"), Some("li"));
        for no in ["", "a", "lina ", "från:li", "5m"] {
            assert_eq!(begun(no), None);
        }
    }

    #[test]
    fn what_can_be_written() {
        let q = Query::parse("möte från:anna@b.se \"god jul\" har:bilaga is:unread efter:2026-01-01 http://a.se");
        assert_eq!(q.words, ["möte", "god jul", "http://a.se"]);
        assert_eq!((q.from[0].as_str(), q.files, q.unread, q.after.is_some()), ("anna@b.se", Some(true), Some(true), true));
        assert_eq!(Query::parse("före:igår").words, ["före:igår"]);
        assert_eq!(Query::parse("-är:favorit").dear, Some(false));
        assert!(Query::parse("  \" ").is_empty());
    }

    #[test]
    fn what_is_not_to_be_there() {
        let q = Query::parse("faktura -påminnelse -från:bo -\"god jul\" \"-5 grader\" e-post -är:läst -har:bilaga i:skickat större:5MB");
        assert_eq!(q.words, ["faktura", "-5 grader", "e-post"]);
        assert_eq!(q.not, [(Column::Any, "påminnelse".into()), (Column::From, "bo".into()), (Column::Any, "god jul".into())]);
        assert_eq!((q.unread, q.files, q.place, q.larger), (Some(true), Some(false), Some(Role::Sent), Some(5_000_000)));
        assert_eq!(q.fts_not().unwrap(), "\"påminnelse\"* OR people_from:\"bo\"* OR \"god jul\"*");
        assert_eq!(Query::parse("a -b -från:c larger:10k").imap(), ["TEXT \"a\" NOT TEXT \"b\" NOT FROM \"c\" LARGER 10000"]);
        assert_eq!(Query::parse("segelbåten -möte -x").plain().unwrap().imap(), ["TEXT \"segelb\" NOT TEXT \"x\""]);
        let q = Query::parse("äldre:6m newer_than:2y");
        assert_eq!((q.before, q.after), (when::days_ago("6m"), when::days_ago("2y")));
        let q = Query::parse("-äldre:3d äldre:ek");
        assert_eq!((q.before, q.after, q.words.len()), (None, when::days_ago("3d"), 1));
        let q = Query::parse("-i:papperskorgen -större:5M -före:2026-01-01 -efter:2026-02-01");
        assert!(q.words.is_empty() && q.not.is_empty() && q.larger.is_none() && q.place.is_none());
        assert_eq!((q.outside, q.smaller), (vec![Role::Trash], Some(5_000_000)));
        assert_eq!((q.after, q.before), (when::parse_day("2026-01-01"), when::parse_day("2026-02-01")));
        assert_eq!(Query::parse("i:köket större:x - --a").words, ["i:köket", "större:x"]);
    }

    #[test]
    fn from_or_to() {
        let q = Query::parse("med:eva with:åsa -med:bo");
        assert_eq!(q.with, ["eva", "åsa"]);
        assert_eq!(q.fts().unwrap(), "{people_from people_to}:\"eva\"* AND {people_from people_to}:\"åsa\"*");
        assert_eq!(q.imap(), ["OR FROM \"eva\" TO \"eva\" OR FROM {4}", "åsa TO {4}", "åsa NOT OR FROM \"bo\" TO \"bo\""]);
        assert_eq!(q.plain().unwrap().with, ["eva"]);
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
