//! Times as people write them, and those that a message can be put off to.

use jiff::civil::{Date, Weekday, time};
use jiff::{Timestamp, ToSpan, Zoned, tz::TimeZone};

use crate::{sv, tr};

pub fn now() -> i64 {
    Timestamp::now().as_second()
}

fn local(t: i64) -> Zoned {
    Timestamp::from_second(t).unwrap_or_default().to_zoned(TimeZone::system())
}

fn month(d: Date) -> &'static str {
    const SV: [&str; 12] = ["jan", "feb", "mars", "apr", "maj", "juni", "juli", "aug", "sep", "okt", "nov", "dec"];
    const EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    (if sv() { SV } else { EN })[d.month() as usize - 1]
}

fn day_name(d: Date) -> &'static str {
    const SV: [&str; 7] = ["mån", "tis", "ons", "tors", "fre", "lör", "sön"];
    const EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    (if sv() { SV } else { EN })[d.weekday().to_monday_zero_offset() as usize]
}

fn clock(z: &Zoned) -> String {
    format!("{:02}:{:02}", z.hour(), z.minute())
}

/// For the list: the time today, the day this week, otherwise the date.
pub fn short(t: i64) -> String {
    short_from(&local(t), &Zoned::now())
}

fn short_from(z: &Zoned, now: &Zoned) -> String {
    let (d, today) = (z.date(), now.date());
    let days = (today - d).get_days();
    let same_year = d.year() == today.year();
    match () {
        () if d == today => clock(z),
        () if d < today && days == 1 => tr("igår", "yesterday").into(),
        () if d < today && days < 7 && (today - 7.days()) < d => day_name(d).into(),
        () if same_year => format!("{} {}", d.day(), month(d)),
        () => d.to_string(),
    }
}

/// For a message that is read, and for when it will be sent.
pub fn long(t: i64) -> String {
    let (z, now) = (local(t), Zoned::now());
    let (d, today) = (z.date(), now.date());
    let day = if d == today {
        tr("idag", "today").to_string()
    } else if d == today + 1.day() {
        tr("imorgon", "tomorrow").to_string()
    } else if d == today - 1.day() {
        tr("igår", "yesterday").to_string()
    } else if d.year() == today.year() {
        format!("{} {} {}", day_name(d), d.day(), month(d))
    } else {
        format!("{} {} {}", d.day(), month(d), d.year())
    };
    format!("{day} {}", clock(&z))
}

/// For those who read it another day: what is quoted, and the agent.
pub fn full(t: i64) -> String {
    let z = local(t);
    let d = z.date();
    format!("{} {} {} {}", d.day(), month(d), d.year(), clock(&z))
}

/// "fre 15 jan 2027".
pub fn whole_day(d: Date) -> String {
    format!("{} {} {} {}", day_name(d), d.day(), month(d), d.year())
}

/// "fre 15 jan 2027 10:00".
pub fn with_day(t: i64) -> String {
    let z = local(t);
    format!("{} {}", whole_day(z.date()), clock(&z))
}

/// For a heading in the list.
pub fn group(t: i64) -> &'static str {
    let (d, today) = (local(t).date(), Zoned::now().date());
    if d >= today {
        tr("Idag", "Today")
    } else if d == today - 1.day() {
        tr("Igår", "Yesterday")
    } else if d > today - 7.days() {
        tr("Senaste veckan", "The last week")
    } else if d > today - 31.days() {
        tr("Senaste månaden", "The last month")
    } else {
        tr("Äldre", "Older")
    }
}

/// When a message can come back, or be sent.
pub fn later() -> Vec<(String, i64)> {
    later_from(&Zoned::now())
}

fn later_from(now: &Zoned) -> Vec<(String, i64)> {
    let at = |d: Date, h: i8| d.to_datetime(time(h, 0, 0, 0)).to_zoned(now.time_zone().clone()).map_or(0, |z| z.timestamp().as_second());
    let today = now.date();
    let next = |w: Weekday| {
        let mut d = today + 1.day();
        while d.weekday() != w {
            d += 1.day();
        }
        d
    };
    let mut v = vec![];
    if now.hour() < 16 {
        v.push((tr("Senare idag", "Later today"), at(today, 18.max(now.hour() + 2))));
    }
    v.push((tr("Imorgon", "Tomorrow"), at(today + 1.day(), 8)));
    let saturday = next(Weekday::Saturday);
    if !matches!(today.weekday(), Weekday::Friday | Weekday::Saturday) {
        v.push((tr("I helgen", "This weekend"), at(saturday, 9)));
    }
    v.push((tr("Nästa vecka", "Next week"), at(next(Weekday::Monday), 8)));
    v.push((tr("Om en månad", "In a month"), at(today + 1.month(), 8)));
    v.into_iter().map(|(s, t)| (s.to_string(), t)).collect()
}

/// "2026-12-24", "2026-12" or "2026": its first second.
pub fn parse_day(s: &str) -> Option<i64> {
    let mut parts = s.split('-').map(|p| p.parse::<i16>().ok());
    let (y, m, d) = (parts.next()??, parts.next().unwrap_or(Some(1))?, parts.next().unwrap_or(Some(1))?);
    if y < 1970 || parts.next().is_some() {
        return None;
    }
    let date = Date::new(y, i8::try_from(m).ok()?, i8::try_from(d).ok()?).ok()?;
    Some(date.to_zoned(TimeZone::system()).ok()?.timestamp().as_second())
}

/// "10d", "2v", "6m" or "1å": the start of the day so long ago.
pub fn days_ago(s: &str) -> Option<i64> {
    days_before(s, &local(now()))
}

fn days_before(s: &str, now: &Zoned) -> Option<i64> {
    let (at, unit) = s.char_indices().next_back()?;
    let n: i32 = s[..at].parse().ok().filter(|n| (1..=1200).contains(n))?;
    let span = match unit {
        'd' => n.days(),
        'v' | 'w' => n.weeks(),
        'm' => n.months(),
        'å' | 'y' => n.years(),
        _ => return None,
    };
    Some(now.checked_sub(span).ok()?.start_of_day().ok()?.timestamp().as_second()).filter(|t| *t > 0)
}

/// "2026-12-24", for the server and for the agent.
pub fn iso_day(t: i64) -> String {
    local(t).date().to_string()
}

/// "24-Dec-2026", as IMAP writes it.
pub fn imap_day(t: i64) -> String {
    const EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let d = local(t).date();
    format!("{}-{}-{}", d.day(), EN[d.month() as usize - 1], d.year())
}

/// "17-Jul-1996 02:44:25 -0700", as a mail server writes it.
pub fn from_imap(s: &str) -> Option<i64> {
    jiff::fmt::strtime::parse("%d-%b-%Y %H:%M:%S %z", s.trim()).ok()?.to_timestamp().ok().map(|t| t.as_second())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(s: &str) -> Zoned {
        s.parse().unwrap()
    }

    #[test]
    fn so_long_ago() {
        let now = z("2026-12-22T15:00:00[Europe/Stockholm]");
        let f = |s| days_before(s, &now).map(|t| Timestamp::from_second(t).unwrap().to_zoned(now.time_zone().clone()).date().to_string());
        assert_eq!(f("10d").as_deref(), Some("2026-12-12"));
        assert_eq!(f("2v").as_deref(), Some("2026-12-08"));
        assert_eq!(f("6m").as_deref(), Some("2026-06-22"));
        assert_eq!(f("1å").as_deref(), Some("2025-12-22"));
        assert_eq!(f("1y"), f("12m"));
        for s in ["", "d", "0d", "-3d", "3", "3x", "99999d", "1200å", "é"] {
            assert_eq!(f(s), None, "{s}");
        }
    }

    #[test]
    fn short_times() {
        let now = z("2026-12-22T15:00:00[Europe/Stockholm]");
        assert_eq!(short_from(&z("2026-12-22T09:05:00[Europe/Stockholm]"), &now), "09:05");
        assert_eq!(short_from(&z("2026-12-21T23:59:00[Europe/Stockholm]"), &now), tr("igår", "yesterday"));
        assert_eq!(short_from(&z("2026-12-18T10:00:00[Europe/Stockholm]"), &now), tr("fre", "Fri"));
        assert_eq!(short_from(&z("2026-11-01T10:00:00[Europe/Stockholm]"), &now), tr("1 nov", "1 Nov"));
        assert_eq!(short_from(&z("2025-11-01T10:00:00[Europe/Stockholm]"), &now), "2025-11-01");
    }

    #[test]
    fn later_times_are_later() {
        for s in ["2026-12-22T09:00:00", "2026-12-25T17:00:00", "2026-12-26T23:30:00", "2026-12-28T00:10:00"] {
            let now = z(&format!("{s}[Europe/Stockholm]"));
            let v = later_from(&now);
            assert!(v.len() >= 3 && v.iter().all(|(_, t)| *t > now.timestamp().as_second()), "{s}");
        }
    }

    #[test]
    fn from_the_server() {
        assert_eq!(from_imap("17-Jul-1996 02:44:25 -0700"), Some(837_596_665));
        assert_eq!(from_imap(" 1-Jan-1970 01:00:00 +0100"), Some(0));
        assert_eq!(from_imap("x"), None);
    }

    #[test]
    fn days() {
        assert!(parse_day("2026-12-24").unwrap() > parse_day("2026-12").unwrap());
        assert!(parse_day("2026").is_some());
        for bad in ["", "x", "2026-13", "2026-02-30", "1-2-3-4", "12"] {
            assert!(parse_day(bad).is_none(), "{bad}");
        }
    }
}
