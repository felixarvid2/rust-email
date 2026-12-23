//! The code in a message that is sent to be typed in somewhere: to log in, or
//! to show that an address is one's own.

use std::sync::LazyLock;

use regex::Regex;

use crate::message::{Auth, Category, Head};

/// So far into a message is looked. The code is at the top.
const FAR: usize = 6000;
/// So far after the word for it a code can be.
const NEAR: usize = 90;

static ABOUT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:engångs|verifierings|verifikations|bekräftelse|säkerhets|inloggnings|aktiverings|autentiserings|åtkomst|pin-?)(?:kod|lösenord)(?:en)?\b|\b(?:din|denna|den här|följande|ange|använd|skriv in) kod(?:en)?\b|\bkoden (?:är|nedan)\b|\bkod(?:en)? för att\b|\bone[- ]time (?:code|pass(?:word|code)|pin)\b|\b(?:verification|security|log-?in|sign-?in|confirmation|authentication|authori[sz]ation|access|activation|device|temporary) (?:code|pin)\b|\bpasscode\b|\botp\b|\b(?:your|this|following)(?: \w+)? code\b|\b(?:use|enter)(?: the)? code\b|\bcode (?:is|below)\b|\bcode to (?:log|sign|verify|confirm|continue|finish|complete)",
    )
    .expect("a rule")
});
/// Codes that are for shopping, for the post or for the door.
static NOT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)rabatt|kampanjkod|värdekod|presentkort|erbjudande|discount|promo|coupon|voucher|gift card|\boff\b").expect("a rule")
});
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:\d{3}[ \u{a0}-]\d{3}|\d{4}[ \u{a0}-]\d{4}|\d{4,8}|[A-Z0-9]{3,5}-[A-Z0-9]{3,5}|[A-Z0-9]{5,10})\b").expect("a rule")
});
static AFTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[*\s]{0,4}(?:är|is) (?:din|your)\b[^\n]{0,40}(?:kod|code|pin|lösenord|password)").expect("a rule"));
static UNIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s?(?:kr\b|sek\b|eur\b|usd\b|€|%|min|sekund|second|timm|hour|dag|day)").expect("a rule"));

/// None for one that may not be from whom it says, or that is sent to many.
pub fn code_of(head: &Head, text: &str) -> Option<String> {
    if head.auth == Auth::Fail || head.category == Category::News { None } else { code(&head.subject, text) }
}

fn code(subject: &str, text: &str) -> Option<String> {
    let all = format!("{subject}\n\n{}", &text[..text.floor_char_boundary(FAR)]);
    let about: Vec<usize> = ABOUT.find_iter(&all).map(|m| m.end()).collect();
    let mut best: Option<(u8, String)> = None;
    let mut last = 0;
    for t in TOKEN.find_iter(&all) {
        let (s, before, after) = (t.as_str(), &all[..t.start()], &all[t.end()..]);
        let digits = s.bytes().filter(u8::is_ascii_digit).count();
        let letters = s.bytes().any(|b| b.is_ascii_uppercase());
        if digits == 0 || !whole(before, after) || UNIT.is_match(after) {
            continue;
        }
        let line = |s: &str| s.trim_matches([' ', '\u{a0}', '\t', '*', '>', '•']).is_empty();
        let alone = line(before.rsplit('\n').next().unwrap_or_default()) && line(after.split('\n').next().unwrap_or_default());
        // A year, or the name of something
        if !alone && (letters && !before.trim_end_matches([' ', '*', '\n']).ends_with(':') || s.len() == 4 && s.starts_with("20")) {
            continue;
        }
        // Between it and the word for it there is no other, and no new sentence
        let near = about
            .iter()
            .rev()
            .find(|e| **e <= t.start())
            .is_some_and(|e| *e >= last && t.start() - e <= NEAR && !all[*e..t.start()].contains(". "));
        let worth = if AFTER.is_match(after) {
            4
        } else if alone && near {
            3
        } else if alone && !about.is_empty() {
            2
        } else {
            u8::from(near)
        };
        last = t.end();
        if worth > 0 && best.as_ref().is_none_or(|(w, _)| worth > *w) {
            best = Some((worth, if letters { s.into() } else { s.chars().filter(char::is_ascii_digit).collect() }));
        }
    }
    best.filter(|_| !NOT.is_match(&all)).map(|(_, s)| s)
}

/// It is not a part of a longer number, of a date, a sum or an address.
fn whole(before: &str, after: &str) -> bool {
    let mut b = before.chars().rev();
    let ok_before = match (b.next(), b.next()) {
        // As in G-482913
        (Some('-'), Some(c)) => c.is_ascii_uppercase(),
        (Some(' ' | '\u{a0}'), Some(c)) => !c.is_ascii_digit() && !matches!(c, '$' | '€' | '£' | '#' | '+'),
        (Some(c), _) => {
            !matches!(c, '#' | '$' | '€' | '£' | '+' | '.' | ',' | ':' | '/' | '=' | '@' | '&' | '?' | '_' | '%')
                || c == ':' && b.next().is_none_or(|c| !c.is_ascii_digit())
        }
        (None, _) => true,
    };
    let mut a = after.chars();
    let ok_after = match (a.next(), a.next()) {
        (Some(' ' | '\u{a0}' | '.' | ',' | ':' | '-'), Some(c)) => !c.is_ascii_digit(),
        (Some(c), _) => !matches!(c, '/' | '@' | '=' | '&' | '_' | '%' | '-'),
        (None, _) => true,
    };
    ok_before && ok_after
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found() {
        for (subject, text, want) in [
            ("482913 är din engångskod", "Skriv in den på sidan.", "482913"),
            ("Logga in", "Din kod är 482 913. Den gäller i 10 minuter.", "482913"),
            ("Your verification code", "Hi Sam,\n\nUse this code to sign in:\n\n482-913\n\nIt is valid until 2027-01-02.", "482913"),
            ("G-482913 is your Google verification code", "", "482913"),
            ("Bekräfta din adress", "Din verifieringskod:\n\n4829\n\nHälsningar\nBanken AB, 111 22 Stockholm\n08-123 45 67", "4829"),
            (
                "Sign in to Example",
                "Copy and paste this temporary login code:\n\nX7K9Q2\n\nIf you did not ask, 12345 people can help.",
                "X7K9Q2",
            ),
            ("Logga in", "Använd den här koden för att logga in:\n\n482 913\n\nDen gäller i 10 minuter.", "482913"),
            ("Security code: ABC-12D", "", "ABC-12D"),
            ("GitHub", "Verification code: 48291355\n\nThis code expires in 15 minutes.", "48291355"),
            ("Kod", "Here is your one-time passcode for order 5512, which you asked for 2026-12-23:\n\n*719 204*\n", "719204"),
        ] {
            assert_eq!(code(subject, text).as_deref(), Some(want), "{subject}");
        }
    }

    #[test]
    fn not_there() {
        for (subject, text) in [
            ("Faktura 482913", "Summa 1200 kr, OCR 48291355. Betala senast 2026-12-30."),
            ("Din rabattkod", "Din kod är 482913 och ger 20 % på allt."),
            ("Bygget är klart", "The code is merged. 4213 tests, no errors.\n\nSee https://example.com/8812345"),
            ("Hej", "Portkoden är 4829, vi ses 18.30!"),
            ("Your code", "Your code is on its way by post to 111 22 Stockholm."),
            ("Order #482913", "Your access code is sent for +46 701234567 within 2000 seconds."),
            ("Ses 2026?", "Säkerhetskoden kommer 2026."),
            ("", ""),
        ] {
            assert_eq!(code(subject, text), None, "{subject}");
        }
    }

    #[test]
    fn only_from_the_real_one() {
        let mut h = Head { subject: "482913 är din engångskod".into(), ..Head::default() };
        assert!(code_of(&h, "").is_some());
        h.auth = Auth::Fail;
        assert!(code_of(&h, "").is_none());
    }
}
