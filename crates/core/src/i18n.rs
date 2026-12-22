//! Swedish when the session's language is Swedish, otherwise English. The
//! same approach as the other programs in the LFS build.

use std::sync::OnceLock;

pub fn sv() -> bool {
    static SV: OnceLock<bool> = OnceLock::new();
    *SV.get_or_init(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
            .is_some_and(|v| v.starts_with("sv"))
    })
}

pub fn tr<'a>(swedish: &'a str, english: &'a str) -> &'a str {
    if sv() { swedish } else { english }
}

/// "1 mejl", "3 mejl" / "1 message", "3 messages".
pub fn mails(n: usize) -> String {
    match (sv(), n) {
        (true, _) => format!("{n} mejl"),
        (false, 1) => "1 message".into(),
        (false, _) => format!("{n} messages"),
    }
}

/// "132 kB", "1,4 MB".
pub fn size(bytes: u64) -> String {
    let units = ["B", "kB", "MB", "GB"];
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 999.5 && unit < units.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    let decimals = usize::from(unit >= 2 && value < 99.95);
    let s = format!("{value:.decimals$} {}", units[unit]);
    if sv() { s.replace('.', ",") } else { s }
}
