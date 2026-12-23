//! Spelling, with the Hunspell dictionaries that the computer has. A word is
//! right if it is in any of the languages: Swedish mail is full of English.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use spellbook::Dictionary;

const PLACES: [&str; 2] = ["/usr/share/hunspell", "/usr/share/myspell/dicts"];
/// More languages than this take much memory and find few mistakes.
const MOST: usize = 4;
/// So many suggestions are shown.
const SUGGESTED: usize = 5;

pub struct Speller {
    languages: Vec<(String, Dictionary)>,
    /// What has been looked up already.
    known: Mutex<HashMap<String, bool>>,
}

impl std::fmt::Debug for Speller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.languages.iter().map(|l| &l.0)).finish()
    }
}

/// The dictionaries to be used: one for each language, the session's own
/// first and then English.
fn choose(mut names: Vec<String>, locale: &str) -> Vec<String> {
    let locale = locale.split(['.', '@']).next().unwrap_or_default();
    let own = locale.split('_').next().unwrap_or_default();
    let language = |n: &str| n.split(['_', '-']).next().unwrap_or_default().to_string();
    let rank = |n: &String| {
        let l = language(n);
        // sv_SE before sv_FI, unless that is what the session is
        let home =
            n.split('_').nth(1).is_some_and(|c| c.eq_ignore_ascii_case(&l)) || matches!(n.as_str(), "sv_SE" | "en_US" | "da_DK" | "nb_NO");
        (l != own, l != "en", l.clone(), n != locale, !home, n.clone())
    };
    names.sort_by_key(rank);
    names.dedup_by_key(|n| language(n));
    names.truncate(MOST);
    names
}

fn read(p: &Path) -> Option<String> {
    let raw = std::fs::read(p).ok()?;
    match String::from_utf8(raw) {
        Ok(s) => Some(s),
        // The other encoding that is common in these files
        Err(e) => Some(e.into_bytes().into_iter().map(char::from).collect()),
    }
}

impl Speller {
    /// Takes some tenths of a second.
    pub fn load() -> Option<Self> {
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
        let mut found: HashMap<String, PathBuf> = HashMap::new();
        for folder in PLACES {
            for f in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let p = f.path();
                if p.extension().is_some_and(|e| e == "dic")
                    && p.with_extension("aff").is_file()
                    && let Some(n) = p.file_stem().and_then(|n| n.to_str())
                    && !n.starts_with("hyph")
                {
                    found.entry(n.into()).or_insert(p);
                }
            }
        }
        let chosen = choose(found.keys().cloned().collect(), &locale.unwrap_or_default());
        let languages: Vec<_> = chosen
            .into_iter()
            .filter_map(|n| {
                let p = &found[&n];
                let d = Dictionary::new(&read(&p.with_extension("aff"))?, &read(p)?).ok()?;
                Some((n, d))
            })
            .collect();
        (!languages.is_empty()).then(|| Self { languages, known: Mutex::default() })
    }

    fn known(&self, word: &str) -> bool {
        if let Some(k) = self.known.lock().unwrap().get(word) {
            return *k;
        }
        let k = self.languages.iter().any(|(_, d)| d.check(word));
        self.known.lock().unwrap().insert(word.into(), k);
        k
    }

    pub fn is_right(&self, word: &str) -> bool {
        // A name with a genitive s after a dash or a colon: "DNS:en"
        let word = word.replace('’', "'");
        self.known(&word) || (word.contains('-') && word.split('-').all(|w| w.chars().count() < 2 || self.known(w)))
    }

    /// The words in a line that are wrong. `also` are right too, in small
    /// letters.
    pub fn wrong(&self, line: &str, also: &HashSet<String>) -> Vec<Range<usize>> {
        words(line).into_iter().filter(|w| !also.contains(&line[w.clone()].to_lowercase()) && !self.is_right(&line[w.clone()])).collect()
    }

    /// What was meant, from the language that the rest of the text is in.
    pub fn suggest(&self, word: &str, text: &str) -> Vec<String> {
        let around: Vec<&str> = text.lines().take(60).flat_map(|l| words(l).into_iter().map(|w| &l[w])).take(300).collect();
        let mut by: Vec<_> = self.languages.iter().map(|(_, d)| (around.iter().filter(|w| d.check(w)).count(), d)).collect();
        by.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        let mut v: Vec<String> = vec![];
        for (_, d) in by {
            let mut s = vec![];
            d.suggest(word, &mut s);
            for w in s {
                // "a-b" for "ab" is in every language and seldom meant
                let split = w.contains('-') && !word.contains('-');
                if v.len() < SUGGESTED && !split && !v.contains(&w) {
                    v.push(w);
                }
            }
            if v.len() >= 3 {
                break;
            }
        }
        v
    }
}

/// The words in a line that can be spelled wrong: not addresses, numbers,
/// abbreviations or what somebody else has written.
pub fn words(line: &str) -> Vec<Range<usize>> {
    if line.starts_with('>') {
        return vec![];
    }
    let mut v = vec![];
    let mut at = 0;
    for piece in line.split_inclusive(char::is_whitespace) {
        let from = at;
        at += piece.len();
        let piece = piece.trim_end();
        let inside = piece.trim_matches(|c: char| !c.is_alphanumeric());
        // An address, a file or a code
        let odd = |c: char| c.is_ascii_digit() || matches!(c, '@' | '\\' | '_' | '=' | '#' | '<' | '>');
        if inside.contains(odd) || inside.contains("://") || piece.starts_with(['@', '#', '/', '~']) || dotted(inside) {
            continue;
        }
        let mut start = None;
        let ends = piece.char_indices().map(|(i, c)| (i, Some(c))).chain([(piece.len(), None)]);
        for (i, c) in ends {
            let letter = c.is_some_and(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-' | '\u{301}' | '\u{308}' | '\u{30a}'));
            match (start, letter) {
                (None, true) => start = Some(i),
                (Some(s), false) => {
                    start = None;
                    let w = &piece[s..i];
                    let t = w.trim_matches(|c: char| !c.is_alphabetic());
                    let s = s + w.find(t).unwrap_or(0);
                    if t.chars().count() > 1 && !shouted(t) {
                        v.push(from + s..from + s + t.len());
                    }
                }
                _ => {}
            }
        }
    }
    v
}

/// "kuvert.se" and "readme.txt", but not "slut.Nästa".
fn dotted(s: &str) -> bool {
    s.split_once('.').is_some_and(|(a, b)| !a.is_empty() && b.starts_with(|c: char| c.is_lowercase()))
}

fn shouted(w: &str) -> bool {
    w.chars().filter(|c| c.is_uppercase()).count() > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> Speller {
        let sv = "SET UTF-8\nTRY aeiouyåäö\nSFX A Y 1\nSFX A 0 en .\n";
        let en = "SET UTF-8\nTRY aeiou\n";
        let d = |a: &str, w: &str| Dictionary::new(a, w).unwrap();
        Speller {
            languages: vec![
                ("sv_SE".into(), d(sv, "4\nhej\ndokument\nmöte/A\npost\n")),
                ("en_US".into(), d(en, "4\nmeeting\ndon't\nthe\ndocument\n")),
            ],
            known: Mutex::default(),
        }
    }

    fn found<'a>(s: &Speller, line: &'a str) -> Vec<&'a str> {
        s.wrong(line, &HashSet::from(["nora".into()])).into_iter().map(|r| &line[r]).collect()
    }

    #[test]
    fn what_is_wrong() {
        let s = small();
        assert_eq!(found(&s, "Hej Nora! Dokumnet till mötet, the meeting."), ["Dokumnet", "till", "mötet"]);
        assert!(found(&s, "don’t, don't 'hej' (hej) hej-post \"hej\"").is_empty());
        // None of these are words
        assert!(found(&s, "anna@exmple.se kuvert.se https://a.b/ccc fil_nman 4kg NATO:s PDF x #tagg ~/dtt").is_empty());
        assert!(found(&s, "> dokumnet").is_empty());
        assert_eq!(found(&s, "hej.Dokumnet hej/dokumnet"), ["Dokumnet", "dokumnet"]);
    }

    #[test]
    fn suggested() {
        let s = small();
        assert_eq!(s.suggest("dokumnet", "hej hej post dokumnet").first().map(String::as_str), Some("dokument"));
        assert_eq!(s.suggest("documnet", "the meeting documnet").first().map(String::as_str), Some("document"));
    }

    #[test]
    fn which_dictionaries() {
        let all = ["en_GB", "en_US", "sv_FI", "sv_SE", "de_AT", "de_DE", "fr", "nl", "ru"];
        let of = |l| choose(all.map(String::from).to_vec(), l);
        assert_eq!(of("sv_SE.UTF-8"), ["sv_SE", "en_US", "de_DE", "fr"]);
        assert_eq!(of("en_GB.UTF-8"), ["en_GB", "de_DE", "fr", "nl"]);
        assert_eq!(of("sv_FI.UTF-8")[0], "sv_FI");
        assert_eq!(of("C")[0], "en_US");
    }

    /// With those of the computer, if it has any.
    #[test]
    #[ignore = "needs the dictionaries"]
    fn the_real_ones() {
        let t = std::time::Instant::now();
        let s = Speller::load().unwrap();
        println!("{s:?} in {:?}", t.elapsed());
        let text = "Hej Lina! Tack för mejlet. Jag har läst igenom dokumentationen och bokat mötesrummet till torsdag eftermiddag. Kan du skicka bakgrundsbilderna och kundundersökningen före lunch? Vi hörs, med vänliga hälsningar. Please find the attached meeting notes, and don’t hesitate to ask.";
        let t = std::time::Instant::now();
        println!("wrong: {:?} in {:?}", found(&s, text), t.elapsed());
        for w in ["dokumnet", "recieve", "imorgonn", "vänligga", "kundundersöknngen", "definitvt"] {
            let t = std::time::Instant::now();
            println!("{w}: {:?} in {:?}", s.suggest(w, text), t.elapsed());
        }
    }
}
