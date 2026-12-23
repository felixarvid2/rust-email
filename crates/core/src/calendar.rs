//! Invitations: what they say, and the answer that the inviter's calendar
//! understands (iTIP, RFC 5546). Nothing is kept in a calendar here; Google's
//! and Outlook's put it in the user's own.

use jiff::Timestamp;
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use url::Url;

use crate::address::{Address, clean, valid};
use crate::provider::Provider;
use crate::{tr, when};

const MAX: usize = 500_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Request,
    Cancel,
    /// Somebody has answered an invitation of the user's.
    Reply,
    /// Only to be known, such as a booked journey.
    Told,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes = 0,
    Maybe = 1,
    No = 2,
}

impl Answer {
    pub fn from_number(n: i64) -> Option<Self> {
        [Self::Yes, Self::Maybe, Self::No].into_iter().find(|a| *a as i64 == n)
    }

    fn word(self) -> &'static str {
        match self {
            Self::Yes => "ACCEPTED",
            Self::Maybe => "TENTATIVE",
            Self::No => "DECLINED",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Yes => tr("Accepterat", "Accepted"),
            Self::Maybe => tr("Kanske", "Tentative"),
            Self::No => tr("Tackat nej", "Declined"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Time {
    Day(Date),
    At(i64),
    /// The clock somewhere that is not known: shown as it is, with the name.
    Clock(DateTime, String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Invitation {
    pub kind: Kind,
    pub title: String,
    pub place: String,
    pub about: String,
    pub organizer: Address,
    /// Those who are asked, and what they have said.
    pub people: Vec<(Address, Option<Answer>)>,
    /// Comes again, as "every week".
    pub again: String,
    /// Together with `once`, which one it is.
    uid: String,
    /// Which time of one that comes again, as it stands in a calendar after
    /// the name of the line.
    once: String,
    sequence: u32,
    start: Option<Time>,
    end: Option<Time>,
}

struct Line {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Line {
    fn param(&self, k: &str) -> Option<&str> {
        self.params.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }

    fn text(&self, max: usize) -> String {
        let mut s = String::new();
        let mut c = self.value.chars();
        while let Some(x) = c.next() {
            match x {
                '\\' => match c.next() {
                    Some('n' | 'N') => s.push('\n'),
                    Some(x) => s.push(x),
                    None => {}
                },
                x => s.push(x),
            }
        }
        s.split('\n').map(clean).collect::<Vec<_>>().join("\n").trim().chars().take(max).collect()
    }

    fn person(&self) -> Address {
        let v = self.value.trim();
        let email = if v.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("mailto:")) { &v[7..] } else { "" };
        Address::new(self.param("CN").unwrap_or_default(), email)
    }

    /// The time in UTC, or else just as it was written: to leave it out would
    /// be to answer for all of them.
    fn which(&self) -> String {
        match self.time() {
            Some(Time::Day(d)) => format!(";VALUE=DATE:{}", d.strftime("%Y%m%d")),
            Some(Time::At(t)) => format!(":{}", utc(t)),
            _ => {
                let no = |s: &str| clean(s).replace('"', "");
                let params: String = self.params.iter().map(|(k, v)| format!(";{}=\"{}\"", no(k), no(v))).collect();
                format!("{params}:{}", clean(&self.value)).chars().take(300).collect()
            }
        }
    }

    fn time(&self) -> Option<Time> {
        let v = self.value.trim();
        if v.len() == 8 {
            return Some(Time::Day(Date::strptime("%Y%m%d", v).ok()?));
        }
        let t = DateTime::strptime("%Y%m%dT%H%M%S", v.trim_end_matches('Z')).ok()?;
        let zone = match self.param("TZID") {
            _ if v.ends_with('Z') => TimeZone::UTC,
            // Without a zone it is the same clock wherever one is
            None => TimeZone::system(),
            Some(n) => match zone(n) {
                Some(z) => z,
                None => return Some(Time::Clock(t, clean(n).chars().take(60).collect())),
            },
        };
        Some(Time::At(t.to_zoned(zone).ok()?.timestamp().as_second()))
    }
}

/// Outlook has names of its own for them.
fn zone(name: &str) -> Option<TimeZone> {
    let name = name.trim().trim_matches('"');
    // "/freeassociation.sourceforge.net/Europe/Stockholm"
    let short = name.rsplitn(3, '/').take(2).collect::<Vec<_>>();
    if let Some(z) = TimeZone::get(name).ok().or_else(|| TimeZone::get(&format!("{}/{}", short.get(1)?, short[0])).ok()) {
        return Some(z);
    }
    let iana = match name.trim_start_matches("(UTC").to_lowercase().as_str() {
        "w. europe standard time" => "Europe/Berlin",
        "romance standard time" => "Europe/Paris",
        "central europe standard time" => "Europe/Budapest",
        "central european standard time" => "Europe/Warsaw",
        "fle standard time" => "Europe/Helsinki",
        "gtb standard time" => "Europe/Bucharest",
        "e. europe standard time" => "Europe/Chisinau",
        "gmt standard time" => "Europe/London",
        "greenwich standard time" => "Atlantic/Reykjavik",
        "turkey standard time" => "Europe/Istanbul",
        "russian standard time" => "Europe/Moscow",
        "israel standard time" => "Asia/Jerusalem",
        "arabian standard time" => "Asia/Dubai",
        "india standard time" => "Asia/Kolkata",
        "china standard time" => "Asia/Shanghai",
        "singapore standard time" => "Asia/Singapore",
        "tokyo standard time" => "Asia/Tokyo",
        "korea standard time" => "Asia/Seoul",
        "aus eastern standard time" => "Australia/Sydney",
        "new zealand standard time" => "Pacific/Auckland",
        "eastern standard time" => "America/New_York",
        "central standard time" => "America/Chicago",
        "mountain standard time" => "America/Denver",
        "us mountain standard time" => "America/Phoenix",
        "pacific standard time" => "America/Los_Angeles",
        "e. south america standard time" => "America/Sao_Paulo",
        "utc" | "customized time zone" => "UTC",
        _ => return None,
    };
    if name.eq_ignore_ascii_case("customized time zone") { None } else { TimeZone::get(iana).ok() }
}

fn lines(ics: &str) -> Vec<Line> {
    let ics = ics.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "");
    ics.lines()
        .take(5000)
        .filter_map(|l| {
            // The value begins at the first colon that is not within quotes
            let mut within = false;
            let mut cuts = vec![];
            let mut colon = None;
            for (i, c) in l.char_indices() {
                match c {
                    '"' => within = !within,
                    ';' if !within => cuts.push(i),
                    ':' if !within => {
                        colon = Some(i);
                        break;
                    }
                    _ => {}
                }
            }
            let colon = colon?;
            cuts.push(colon);
            let params = cuts.windows(2).filter_map(|w| {
                let (k, v) = l[w[0] + 1..w[1]].split_once('=')?;
                Some((k.to_uppercase(), v.trim_matches('"').to_string()))
            });
            Some(Line { name: l[..cuts[0]].to_uppercase(), params: params.collect(), value: l[colon + 1..].to_string() })
        })
        .collect()
}

pub fn read(ics: &str) -> Option<Invitation> {
    if ics.len() > MAX {
        return None;
    }
    let all = lines(ics);
    let begins = |l: &Line, w: &str| l.name == "BEGIN" && l.value.trim().eq_ignore_ascii_case(w);
    let first = all.iter().position(|l| begins(l, "VEVENT"))?;
    let method = all.iter().find(|l| l.name == "METHOD").map(|l| l.value.trim().to_uppercase()).unwrap_or_default();
    // An alarm in it has lines with the same names
    let mut event: Vec<&Line> = vec![];
    let mut depth = 0;
    for l in &all[first + 1..] {
        match l.name.as_str() {
            "BEGIN" => depth += 1,
            "END" if depth == 0 => break,
            "END" => depth -= 1,
            _ if depth == 0 => event.push(l),
            _ => {}
        }
    }
    let get = |k: &str| event.iter().find(|l| l.name == k);
    let text = |k: &str, max| get(k).map(|l| l.text(max)).unwrap_or_default();
    let start = get("DTSTART").and_then(|l| l.time());
    let end = get("DTEND").and_then(|l| l.time()).or_else(|| {
        let long: jiff::Span = get("DURATION")?.value.trim().parse().ok()?;
        match start.as_ref()? {
            Time::At(t) => Some(Time::At(
                Timestamp::from_second(*t).ok()?.to_zoned(TimeZone::system()).checked_add(long).ok()?.timestamp().as_second(),
            )),
            _ => None,
        }
    });
    let people = event.iter().filter(|l| l.name == "ATTENDEE").take(300).map(|l| {
        let said = match l.param("PARTSTAT").unwrap_or_default().to_uppercase().as_str() {
            "ACCEPTED" => Some(Answer::Yes),
            "TENTATIVE" => Some(Answer::Maybe),
            "DECLINED" => Some(Answer::No),
            _ => None,
        };
        (l.person(), said)
    });
    Some(Invitation {
        kind: match method.as_str() {
            "REQUEST" => Kind::Request,
            "CANCEL" => Kind::Cancel,
            "REPLY" => Kind::Reply,
            _ => Kind::Told,
        },
        title: text("SUMMARY", 300).replace('\n', " "),
        place: text("LOCATION", 300).replace('\n', " "),
        about: text("DESCRIPTION", 5000),
        organizer: get("ORGANIZER").map(|l| l.person()).unwrap_or_default(),
        people: people.collect(),
        again: get("RRULE").map(|l| again(&l.value)).unwrap_or_default(),
        uid: get("UID").map(|l| l.value.trim().chars().take(1000).collect()).unwrap_or_default(),
        once: get("RECURRENCE-ID").map(|l| l.which()).unwrap_or_default(),
        sequence: get("SEQUENCE").and_then(|l| l.value.trim().parse().ok()).unwrap_or(0),
        start,
        end,
    })
}

fn again(rule: &str) -> String {
    let get = |k: &str| rule.split(';').find_map(|p| p.split_once('=').filter(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v));
    let n: u32 = get("INTERVAL").and_then(|v| v.parse().ok()).unwrap_or(1);
    let (one, other, sv, en) = match get("FREQ").unwrap_or_default().to_uppercase().as_str() {
        "DAILY" => ("varje dag", "every day", "dag", "days"),
        "WEEKLY" => ("varje vecka", "every week", "vecka", "weeks"),
        "MONTHLY" => ("varje månad", "every month", "månad", "months"),
        "YEARLY" => ("varje år", "every year", "år", "years"),
        _ => return tr("flera gånger", "several times").into(),
    };
    match n {
        0 | 1 => tr(one, other).into(),
        2 if crate::sv() => format!("varannan {sv}").replace("varannan år", "vartannat år"),
        n if crate::sv() => format!("var {n}:e {sv}"),
        n => format!("every {n} {en}"),
    }
}

impl Invitation {
    /// The same for every message about the same thing, until it is changed:
    /// then there has to be another answer.
    pub fn key(&self) -> String {
        format!("{} {} {}", self.uid, self.once, self.sequence)
    }

    pub fn is_over(&self) -> bool {
        self.again.is_empty()
            && match self.end.as_ref().or(self.start.as_ref()) {
                Some(Time::At(t)) => *t < when::now(),
                Some(Time::Day(d)) => *d < jiff::Zoned::now().date(),
                _ => false,
            }
    }

    /// Whether there is somebody to answer, who wants to know.
    pub fn can_answer(&self) -> bool {
        self.kind == Kind::Request && !self.uid.is_empty() && valid(&self.organizer.email)
    }

    /// When it is, on the user's clock.
    pub fn when(&self) -> String {
        self.start.as_ref().map(|s| between(s, self.end.as_ref())).unwrap_or_default()
    }

    /// What it is about in words, for the list and for the agent.
    pub fn words(&self) -> String {
        let what = match self.kind {
            Kind::Request => tr("Inbjudan", "Invitation"),
            Kind::Cancel => tr("Inställt", "Cancelled"),
            Kind::Reply => tr("Svar på inbjudan", "Answer to an invitation"),
            Kind::Told => tr("Händelse", "Event"),
        };
        let mut v = vec![format!("{what}: {}", self.title)];
        let mut add = |k: &str, w: &str| {
            if !w.is_empty() {
                v.push(format!("{k}: {w}"));
            }
        };
        add(tr("När", "When"), &[self.when(), self.again.clone()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(", "));
        add(tr("Var", "Where"), &self.place);
        if self.kind == Kind::Reply
            && let Some((who, Some(a))) = self.people.first()
        {
            add(who.short(), a.title());
        }
        if !self.about.is_empty() {
            v.push(self.about.clone());
        }
        v.join("\n\n")
    }

    /// The answer, as a calendar.
    pub fn reply(&self, me: &Address, a: Answer) -> String {
        let me = self.people.iter().map(|(p, _)| p).find(|p| p.is(&me.email)).unwrap_or(me);
        let mut v = vec![
            "BEGIN:VCALENDAR".into(),
            "PRODID:-//Kuvert//Kuvert//EN".into(),
            "VERSION:2.0".into(),
            "METHOD:REPLY".into(),
            "BEGIN:VEVENT".into(),
            format!("UID:{}", clean(&self.uid)),
            format!("SEQUENCE:{}", self.sequence),
            format!("DTSTAMP:{}", utc(when::now())),
            format!("ORGANIZER{}:mailto:{}", cn(&self.organizer), self.organizer.email),
            format!("ATTENDEE{};PARTSTAT={}:mailto:{}", cn(me), a.word(), me.email),
        ];
        // One that comes again is told by its name alone: its times are those
        // of the first, in a zone that would have to come along
        if !self.once.is_empty() {
            v.push(format!("RECURRENCE-ID{}", self.once));
        }
        let mut time = |name: &str, t: &Option<Time>| {
            if let Some((t, s)) = t.as_ref().and_then(|t| Some((t, stamp(t)?))) {
                v.push(if matches!(t, Time::Day(_)) { format!("{name};VALUE=DATE:{s}") } else { format!("{name}:{s}") });
            }
        };
        if self.again.is_empty() {
            time("DTSTART", &self.start);
            time("DTEND", &self.end);
        }
        v.extend([format!("SUMMARY:{}", escaped(&self.title)), "END:VEVENT".into(), "END:VCALENDAR".into()]);
        v.iter().map(|l| fold(l)).collect()
    }
}

fn between(start: &Time, end: Option<&Time>) -> String {
    let name = |t: &Time| match t {
        Time::Day(d) => when::whole_day(*d),
        Time::At(t) => when::with_day(*t),
        Time::Clock(t, zone) => format!("{} {:02}:{:02} ({zone})", when::whole_day(t.date()), t.hour(), t.minute()),
    };
    let first = name(start);
    match (start, end) {
        // The last day is the one after
        (Time::Day(a), Some(Time::Day(b))) => match b.yesterday() {
            Ok(b) if b > *a => format!("{first} – {}", when::whole_day(b)),
            _ => first,
        },
        (Time::At(a), Some(Time::At(b))) if b > a => {
            let last = when::with_day(*b);
            let (day, clock) = last.rsplit_once(' ').unwrap_or(("", &last));
            if first.starts_with(day) { format!("{first}–{clock}") } else { format!("{first} – {last}") }
        }
        _ => first,
    }
}

/// Something that a letter tells of, for the user to put in the calendar.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub title: String,
    pub place: String,
    start: Time,
    end: Time,
}

impl Event {
    /// Days as 2027-01-15 and times as 2027-01-15T10:00, on the user's clock.
    pub fn new(title: &str, place: &str, start: &str, end: &str) -> Option<Self> {
        let time = |s: &str| {
            let s = s.trim();
            if s.len() == 10 {
                return Some(Time::Day(s.parse().ok()?));
            }
            let t: DateTime = s.parse().ok()?;
            Some(Time::At(t.to_zoned(TimeZone::system()).ok()?.timestamp().as_second()))
        };
        let start = time(start)?;
        let end = match (&start, time(end)) {
            // The last day is told, and the one after is what is kept
            (Time::Day(a), Some(Time::Day(b))) if b >= *a => Time::Day(b.tomorrow().ok()?),
            (Time::Day(a), _) => Time::Day(a.tomorrow().ok()?),
            (Time::At(a), Some(Time::At(b))) if b > *a => Time::At(b),
            (Time::At(a), _) => Time::At(a + 3600),
            (Time::Clock(..), _) => return None,
        };
        let short = |s: &str| clean(s).trim().chars().take(200).collect::<String>();
        let title = short(title);
        (!title.is_empty()).then(|| Self { title, place: short(place), start, end })
    }

    pub fn when(&self) -> String {
        between(&self.start, Some(&self.end))
    }

    /// Where the user's own calendar has it filled in, to look at and save.
    pub fn link(&self, provider: Provider, email: &str) -> Option<Url> {
        let (a, b) = (stamp(&self.start)?, stamp(&self.end)?);
        let whole = matches!(self.start, Time::Day(_));
        let u = match provider {
            Provider::Google => Url::parse_with_params(
                "https://calendar.google.com/calendar/render",
                [
                    ("action", "TEMPLATE"),
                    ("text", &self.title),
                    ("dates", &format!("{a}/{b}")),
                    ("location", &self.place),
                    ("authuser", email),
                ],
            ),
            Provider::Microsoft => {
                let iso = |t: &Time| match t {
                    Time::Day(d) => d.to_string(),
                    Time::At(t) => Timestamp::from_second(*t).unwrap_or_default().to_string(),
                    Time::Clock(t, _) => t.to_string(),
                };
                Url::parse_with_params(
                    "https://outlook.live.com/calendar/0/deeplink/compose",
                    [
                        ("path", "/calendar/action/compose"),
                        ("rru", "addevent"),
                        ("subject", &self.title),
                        ("startdt", &iso(&self.start)),
                        ("enddt", &iso(&self.end)),
                        ("allday", if whole { "true" } else { "false" }),
                        ("location", &self.place),
                    ],
                )
            }
        };
        u.ok()
    }

    /// For any other calendar.
    pub fn file(&self) -> Result<String, String> {
        let line = |name: &str, t: &Time| match t {
            Time::Day(_) => format!("{name};VALUE=DATE:{}", stamp(t).unwrap_or_default()),
            _ => format!("{name}:{}", stamp(t).unwrap_or_default()),
        };
        let v = [
            "BEGIN:VCALENDAR".into(),
            "PRODID:-//Kuvert//Kuvert//EN".into(),
            "VERSION:2.0".into(),
            "BEGIN:VEVENT".into(),
            format!("UID:{}@kuvert", crate::secrets::hex(&crate::secrets::random::<16>()?)),
            format!("DTSTAMP:{}", utc(when::now())),
            line("DTSTART", &self.start),
            line("DTEND", &self.end),
            format!("SUMMARY:{}", escaped(&self.title)),
            format!("LOCATION:{}", escaped(&self.place)),
            "END:VEVENT".into(),
            "END:VCALENDAR".into(),
        ];
        Ok(v.iter().map(|l| fold(l)).collect())
    }
}

fn escaped(s: &str) -> String {
    clean(s).replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,")
}

fn cn(a: &Address) -> String {
    let n: String = clean(&a.name).chars().filter(|c| *c != '"').collect();
    if n.trim().is_empty() { String::new() } else { format!(";CN=\"{}\"", n.trim()) }
}

fn utc(t: i64) -> String {
    Timestamp::from_second(t).unwrap_or_default().to_zoned(TimeZone::UTC).strftime("%Y%m%dT%H%M%SZ").to_string()
}

fn stamp(t: &Time) -> Option<String> {
    match t {
        Time::Day(d) => Some(d.strftime("%Y%m%d").to_string()),
        Time::At(t) => Some(utc(*t)),
        Time::Clock(..) => None,
    }
}

/// No line may be longer than 75 bytes.
fn fold(l: &str) -> String {
    let mut s = String::new();
    let mut n = 0;
    for c in l.chars() {
        if n + c.len_utf8() > 74 {
            s.push_str("\r\n ");
            n = 1;
        }
        s.push(c);
        n += c.len_utf8();
    }
    s + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICS: &str = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VTIMEZONE\r\nTZID:W. Europe Standard Time\r\nBEGIN:STANDARD\r\nDTSTART:16010101T030000\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:abc-1@example.org\r\nSEQUENCE:2\r\nORGANIZER;CN=\"Ek, Eva: chef\":MAILTO:eva@example.org\r\nATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE;CN=Sam:mailto:sam@exa\r\n mple.com\r\nATTENDEE;PARTSTAT=DECLINED:mailto:bo@example.org\r\nDTSTART;TZID=W. Europe Standard Time:20270115T100000\r\nDTEND;TZID=W. Europe Standard Time:20270115T113000\r\nSUMMARY:Budget\\, del 2\r\nLOCATION:Rum 4\r\nDESCRIPTION:Hej\\nTa med siffror\r\nBEGIN:VALARM\r\nDESCRIPTION:REMINDER\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn asked_and_answered() {
        let i = read(ICS).unwrap();
        assert!(i.can_answer());
        assert_eq!((i.title.as_str(), i.place.as_str(), i.about.as_str()), ("Budget, del 2", "Rum 4", "Hej\nTa med siffror"));
        assert_eq!((i.organizer.name.as_str(), i.organizer.email.as_str()), ("Ek, Eva: chef", "eva@example.org"));
        assert_eq!(i.people.len(), 2);
        assert_eq!((i.people[0].0.email.as_str(), i.people[1].1), ("sam@example.com", Some(Answer::No)));
        assert_eq!(i.start, Some(Time::At(1_800_003_600)));
        let r = i.reply(&Address::new("Sam", "SAM@example.com"), Answer::Yes);
        assert!(r.contains("DTSTART:20270115T090000Z\r\n") && r.contains("METHOD:REPLY") && r.contains("SEQUENCE:2"), "{r}");
        assert!(r.lines().all(|l| l.len() <= 75));
        // And what the inviter's program makes of it
        let back = read(&r).unwrap();
        assert_eq!((back.kind, back.key(), back.title), (Kind::Reply, i.key(), i.title));
        assert_eq!(back.people, [(Address::new("Sam", "sam@example.com"), Some(Answer::Yes))]);
        assert_eq!(back.organizer, i.organizer);
    }

    #[test]
    fn other_kinds() {
        let e = |more: &str| read(&format!("BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:1\n{more}\nEND:VEVENT\nEND:VCALENDAR")).unwrap();
        let days = e("DTSTART;VALUE=DATE:20270701\nDTEND;VALUE=DATE:20270704");
        assert!(days.kind == Kind::Told && !days.can_answer() && days.when().contains(" – "), "{}", days.when());
        assert_eq!(e("RRULE:FREQ=WEEKLY;INTERVAL=2").again, tr("varannan vecka", "every 2 weeks"));
        assert!(e("DTSTART;TZID=Mars/Base:20270701T100000").when().ends_with("10:00 (Mars/Base)"));
        assert!(e("DTSTART:20200101T100000Z\nDURATION:PT1H").is_over());
        let one = e("RECURRENCE-ID:20270701T100000Z\nDTSTART:x\nSEQUENCE:-");
        assert_eq!((one.key().as_str(), one.when().as_str()), ("1 :20270701T100000Z 0", ""));
        for bad in ["", "BEGIN:VEVENT", "BEGIN:VEVENT\n:;:\n;\"\nATTENDEE:mailt\nATTENDEE:mailto:\nDTSTART:2027åäö0\nEND"] {
            let _ = read(bad).map(|i| (i.words(), i.when(), i.reply(&Address::default(), Answer::No)));
        }
        // Nobody writes lines of their own into the answer
        let evil = e("ORGANIZER;CN=x\\nATTENDEE:mailto:a@example.org\nSUMMARY:a\\nATTENDEE:b");
        assert!(!evil.reply(&Address::new("a\r\nX:1", "a@b.se"), Answer::Yes).contains("\r\nX:") && !evil.title.contains('\n'));
    }

    #[test]
    fn events_for_the_calendar() {
        let e = Event::new("Test, med kunden", "Studio; 4", "2027-01-15", "").unwrap();
        let u = e.link(Provider::Google, "a@b.example").unwrap().to_string();
        assert!(
            u.contains("dates=20270115%2F20270116") && u.contains("text=Test%2C+med+kunden") && u.contains("authuser=a%40b.example"),
            "{u}"
        );
        let ics = e.file().unwrap();
        assert!(ics.contains("DTSTART;VALUE=DATE:20270115\r\n") && ics.contains("SUMMARY:Test\\, med kunden\r\n"), "{ics}");
        let back = read(&ics).unwrap();
        assert_eq!((back.title.as_str(), back.place.as_str(), back.when()), ("Test, med kunden", "Studio; 4", e.when()));
        // An hour, when no end is told or it is before the start
        for end in ["", "2027-01-15T09:00", "nej"] {
            let e = Event::new("x", "", "2027-01-15T10:00", end).unwrap();
            assert!(e.when().ends_with("10:00–11:00"), "{}", e.when());
            assert!(e.link(Provider::Microsoft, "").unwrap().as_str().contains("allday=false"));
        }
        assert!(Event::new("x", "", "2027-01-15", "2027-01-17").unwrap().file().unwrap().contains("DTEND;VALUE=DATE:20270118"));
        for (title, start) in [("", "2027-01-15"), ("x", ""), ("x", "på tisdag"), ("x", "2027-02-30")] {
            assert!(Event::new(title, "", start, "").is_none());
        }
    }

    #[test]
    fn one_of_many_is_answered_alone() {
        let of = |once: &str, n: u32| {
            read(&format!("BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:1\r\nSEQUENCE:{n}\r\nORGANIZER:mailto:eva@b.example\r\n{once}DTSTART:20270115T100000Z\r\nSUMMARY:M\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"))
                .unwrap()
        };
        let me = Address::new("Sam", "sam@example.com");
        for (line, want) in [
            ("RECURRENCE-ID:20270115T100000Z\r\n", "RECURRENCE-ID:20270115T100000Z\r\n"),
            ("RECURRENCE-ID;VALUE=DATE:20270115\r\n", "RECURRENCE-ID;VALUE=DATE:20270115\r\n"),
            ("RECURRENCE-ID;TZID=Some Standard Time:20270115T100000\r\n", "RECURRENCE-ID;TZID=\"Some Standard Time\":20270115T100000\r\n"),
        ] {
            let i = of(line, 0);
            assert!(i.reply(&me, Answer::No).contains(want), "{}", i.reply(&me, Answer::No));
            assert_ne!(i.key(), of("", 0).key());
        }
        assert!(!of("", 0).reply(&me, Answer::No).contains("RECURRENCE"));
        // Moved to another time, it has to be answered again
        assert_ne!(of("", 0).key(), of("", 1).key());
    }
}
