//! Letters that have been broken in every way that chance finds: none of them
//! may stop the program or keep it busy. The rounds are few in ordinary runs;
//! ROUNDS=200000 for more.

use std::time::{Duration, Instant};

use kuvert_core::address::Address;
use kuvert_core::calendar::{self, Answer};
use kuvert_core::trust::{self, Known};
use kuvert_core::{ask, html, links, message};

/// The same every time, so that what is found can be found again.
struct Dice(u64);

impl Dice {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n.max(1) as u64).unwrap()
    }
}

const LETTERS: [&str; 5] = [
    "Authentication-Results: mx.google.com; dkim=pass header.d=a.example; spf=pass smtp.mailfrom=x@a.example; dmarc=pass header.from=a.example\r\nFrom: \"Eva, B\" <eva@a.example>\r\nTo: a@b.example, =?utf-8?B?w4XDpMO2?= <c@d.example>\r\nSubject: =?iso-8859-1?Q?R=E4ksm=F6rg=E5s?=\r\nMessage-ID: <1@a.example>\r\nReferences: <2@a.example> <3@a.example>\r\nDate: Tue, 22 Dec 2026 10:00:00 +0100\r\nList-Unsubscribe: <mailto:x@a.example?subject=bort>, <https://a.example/u>\r\nContent-Type: multipart/mixed; boundary=\"X\"\r\n\r\n--X\r\nContent-Type: multipart/alternative; boundary=\"Y\"\r\n\r\n--Y\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHej\r\n> Citat\r\n--Y\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<p style=3D\"display:none\">x</p><b>Hej</b>\r\n--Y--\r\n--X\r\nContent-Type: application/pdf; name=\"a.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQ=\r\n--X--\r\n",
    "From: a@b.example\r\nContent-Type: text/html\r\n\r\n<html><head><style>p{color:red}</style></head><body><table><tr><td width=1><img src='https://t.example/o.gif?x=1' width=1 height=1></td><td><a href='https://a.example/&#x41;?utm_source=x'>paypal.com</a></td></tr></table><blockquote><ul><li>ett<li>två</ul><pre>  x\n y</pre></blockquote><img src=\"data:image/png;base64,iVBORw0KGgo=\"><img src='cid:a'></body></html>",
    "From: a@b.example\r\nContent-Type: text/calendar; method=REQUEST\r\n\r\nBEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:1\r\nORGANIZER;CN=\"Eva; B\":mailto:eva@a.example\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:a@b.example\r\nDTSTART;TZID=W. Europe Standard Time:20270115T100000\r\nDURATION:PT1H30M\r\nRRULE:FREQ=WEEKLY;INTERVAL=2\r\nSUMMARY:M\\, x\r\nDESCRIPTION:lång\r\n rad\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
    "From: \r\n =?utf-8?Q?=F0=9F=98=80?= <x@xn--80ak6aa92e.com>\r\nReply-To: <y@z.example>\r\nContent-Type: text/plain; format=flowed\r\n\r\nSe https://user@evil.example:99/a?b=c#d och www.x.example, koden är 123 456.\r\n\r\nDen 1 jan skrev A:\r\n> b\r\n>> c\r\n",
    "Content-Type: message/rfc822\r\n\r\nFrom: a@b.example\r\nContent-Type: multipart/related; boundary=Q\r\n\r\n--Q\r\nContent-Type: text/html\r\n\r\n<p>a\r\n--Q\r\nContent-ID: <a>\r\nContent-Type: image/gif\r\n\r\nGIF89a\r\n--Q--",
];

const BITS: [&str; 26] = [
    "<",
    ">",
    "\"",
    "&",
    "\r\n",
    "\r\n\r\n",
    "--X\r\n",
    ";",
    ":",
    "=",
    "\0",
    "å",
    "\u{202e}",
    "😀",
    "<div>",
    "</div>",
    "<table>",
    "<a href=",
    "&#",
    "=?utf-8?B?",
    "%",
    "\\",
    "<!--",
    "<style>",
    "BEGIN:VEVENT\r\n",
    "99999999999999999999",
];

fn broken(d: &mut Dice) -> Vec<u8> {
    let mut v = LETTERS[d.next(LETTERS.len())].as_bytes().to_vec();
    for _ in 0..=d.next(6) {
        if v.is_empty() {
            break;
        }
        let at = d.next(v.len());
        match d.next(6) {
            0 => v[at] = u8::try_from(d.next(256)).unwrap(),
            1 => drop(v.drain(at..(at + d.next(40)).min(v.len()))),
            2 => drop(v.splice(at..at, BITS[d.next(BITS.len())].bytes())),
            3 => {
                let piece = v[at..(at + d.next(60)).min(v.len())].to_vec();
                let to = d.next(v.len());
                drop(v.splice(to..to, piece));
            }
            4 => {
                let many = BITS[d.next(BITS.len())].repeat(d.next(300));
                drop(v.splice(at..at, many.bytes()));
            }
            _ => v.truncate(at.max(1)),
        }
    }
    v
}

fn all_of(raw: &[u8]) {
    let h = message::head(raw);
    let b = message::body(raw);
    assert!(!h.subject.contains(['\n', '\r', '\0']) && !h.from.email.contains(['\n', '\r', '\0']), "{h:?}");
    let known = Known::default();
    let _ = trust::notes(&h, &known, &b.page.links(), &b.attachments);
    let _ = (message::preview(&b.page), b.page.words(true, true), b.page.words_for_agent(true), b.page.remote());
    for (i, a) in b.attachments.iter().enumerate() {
        assert!(!kuvert_core::files::safe_name(&a.name).contains(['/', '\0']), "{}", a.name);
        let _ = message::attachment(raw, i);
    }
    for (l, words) in b.page.links() {
        if let Some(u) = links::allowed(&l) {
            assert!(matches!(u.scheme(), "http" | "https" | "mailto"), "{u}");
            let _ = (links::doubts(&u, &words), links::without_tracking(&u), links::unwrapped(&u));
        }
    }
    if let Some(i) = &b.invitation {
        let r = i.reply(&Address::new("Sam", "sam@example.com"), Answer::Maybe);
        assert!(r.split("\r\n").all(|l| l.len() <= 75 && !l.contains(['\r', '\n'])), "{r}");
        let _ = (i.when(), i.words(), i.is_over(), i.key(), calendar::read(&r));
    }
    if let Some(s) = message::html_source(raw) {
        let _ = html::original(&s, "x", false);
    }
}

#[test]
fn broken_letters() {
    let rounds: u64 = std::env::var("ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(4000);
    let threads = 4;
    std::thread::scope(|s| {
        for t in 0..threads {
            s.spawn(move || {
                for n in 0..rounds / threads {
                    let seed = (n * threads + t + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                    let raw = broken(&mut Dice(seed));
                    let start = Instant::now();
                    if let Err(e) = std::panic::catch_unwind(|| all_of(&raw)) {
                        println!("seed {seed}: {}", String::from_utf8_lossy(&raw));
                        std::panic::resume_unwind(e);
                    }
                    assert!(start.elapsed() < Duration::from_secs(3), "seed {seed}: {:?}", start.elapsed());
                }
            });
        }
    });
}

/// Small letters that are made to take long.
#[test]
fn made_to_be_slow() {
    let html = |s: String| format!("From: a@b.example\r\nContent-Type: text/html\r\n\r\n{s}");
    let all = [
        html("<div>".repeat(200_000)),
        html("<table><tr><td>".repeat(60_000)),
        html("<b><i><a href=x>".repeat(60_000)),
        html("<font><p>".repeat(60_000)),
        html("&".repeat(1_000_000)),
        html("<i>a</i><u style=display:inline-block>bbbbb</u>".repeat(55_000)),
        html("<u style=display:inline-block>bbbbb".repeat(55_000)),
        html("<".repeat(1_000_000)),
        html("<!--".repeat(200_000)),
        html(format!("<p style=\"{}\">x", "a:b;".repeat(200_000))),
        html("<a href=https://a.example>x</a>".repeat(60_000)),
        html(format!("<p>{}", "ord https://a.example/x ".repeat(60_000))),
        format!("From: a@b.example\r\n\r\n{}", "> ".repeat(500_000)),
        format!("From: a@b.example\r\n\r\n{}", ">\n".repeat(500_000)),
        format!("From: {}\r\n\r\nx", "a@b.example, ".repeat(100_000)),
        format!("From: a@b.example\r\nReferences: {}\r\n\r\nx", "<a@b> ".repeat(200_000)),
        format!("Subject: {}\r\n\r\nx", "=?utf-8?B?w6U=?= ".repeat(100_000)),
        format!("Content-Type: text/calendar\r\n\r\nBEGIN:VEVENT\r\n{}", "ATTENDEE;CN=\"x\":mailto:a@b.example\r\n".repeat(12_000)),
        format!("Content-Type: text/calendar\r\n\r\nBEGIN:VEVENT\r\nSUMMARY:{}", ";=\":".repeat(100_000)),
        "Content-Type: multipart/mixed; boundary=X\r\n\r\n".to_string()
            + &"--X\r\nContent-Type: multipart/mixed; boundary=X\r\n\r\n".repeat(20_000),
        "Content-Type: message/rfc822\r\n\r\n".repeat(20_000),
    ];
    // At the same time, as they stand in no one's way
    std::thread::scope(|s| {
        for (i, raw) in all.iter().enumerate() {
            s.spawn(move || {
                let start = Instant::now();
                all_of(raw.as_bytes());
                assert!(start.elapsed() < Duration::from_secs(20), "{i}: {:?}", start.elapsed());
                println!("{i}: {:?}", start.elapsed());
            });
        }
    });
    let _ = ask::Task::Summary;
}

/// Tables, boxes and lists in each other in every way.
#[test]
fn any_layout() {
    const TAGS: [&str; 31] = [
        "<table>",
        "</table>",
        "<tr>",
        "</tr>",
        "<td>",
        "<td align=right>",
        "<td colspan=3>",
        "<th colspan=0>",
        "</td>",
        "<div style='display:flex'>",
        "<div style='display:inline-flex;flex-direction:column;background:#000'>",
        "</div>",
        "<p class=MsoListParagraph style='mso-list:l0 level9'>",
        "<p>",
        "<span style='background:red'>",
        "</span>",
        "<a href='https://a.example/' style='background-color:#ab1'>",
        "</a>",
        "<b>",
        "<ul><li>",
        "<blockquote>",
        "<br>",
        "<img src='https://a.example/x.png' width=50>",
        "<td bgcolor=navy>",
        "<span style='display:inline-block'>",
        "<u style='display:table-cell'>",
        "<div style='font-size:0'>",
        "<td style='font-size:14px'>",
        "<p style='white-space:pre-wrap'>",
        "<style>",
        "</style>",
    ];
    const WORDS: [&str; 10] = ["Hej", "1. ", "· å", " ", "&nbsp;", "412,00 kr", "\n", "Räksmörgås med sås och lite till", "o  x", "åäöåäö"];
    let rounds = std::env::var("ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(4_000);
    let mut d = Dice(0x5eed_1ab1);
    for i in 0..rounds {
        let mut s = String::new();
        for _ in 0..d.next(60) {
            s.push_str(if d.next(3) == 0 { WORDS[d.next(WORDS.len())] } else { TAGS[d.next(TAGS.len())] });
        }
        let p = html::from_html(&s);
        for b in &p.blocks {
            let html::Block::Text { spans, kind, .. } = b else { continue };
            assert!(!spans.is_empty(), "{i}: {s}");
            if let html::Kind::Row(r) = kind {
                let mut at = 0;
                for c in &r.cells {
                    assert!(c.spans.start >= at && c.spans.start < c.spans.end && c.spans.end <= spans.len(), "{i}: {s}");
                    let wide: u16 = r.widths[c.columns.clone()].iter().sum();
                    assert!(wide > 0 && r.letters >= 4, "{i}: {s}");
                    at = c.spans.end;
                }
            }
        }
        assert!(!p.words(true, true).contains("\n\n\n"), "{i}: {s}");
        let again = html::from_html(&p.for_letter(|_| (i % 2 == 0).then(|| "https://a.example/x.png".into())).unwrap()).words(false, true);
        // Cells that are just too long to be a row have no dots between them
        let tight = |s: &str| s.replace(['>', '·'], "").split_whitespace().collect::<String>();
        assert_eq!(tight(&again), tight(&p.words(false, true)), "{i}: {s}");
        let paper = html::printed("x", "", &[html::Sheet { page: p, quoted: true, ..Default::default() }]);
        for t in ["span", "div", "p", "b", "blockquote"] {
            let (open, close) = (
                paper.matches(&format!("<{t}>")).count() + paper.matches(&format!("<{t} ")).count(),
                paper.matches(&format!("</{t}>")).count(),
            );
            assert_eq!(open, close, "{t} {i}: {s}");
        }
    }
}
