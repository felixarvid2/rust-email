//! How long it takes with a lot of mail. Run by hand:
//! cargo test --release -p kuvert-core --test large -- --ignored --nocapture

use std::time::Instant;

use kuvert_core::provider::Provider;
use kuvert_core::query::Query;
use kuvert_core::store::{Arrived, Filter, Flags, Role, Sort, Store, View};

const ALL: u32 = 30_000;

fn letter(n: u32) -> (Arrived, Vec<u8>) {
    let who = n % 700;
    let files = n.is_multiple_of(5);
    let refs = if n.is_multiple_of(3) { String::new() } else { format!("In-Reply-To: <m{}@x.example>\r\n", n - n % 3) };
    let (month, day, hour) = (1 + n / 3400, 1 + (n / 121) % 28, (n / 5) % 24);
    let header = format!(
        "From: Person {who} <p{who}@firma{}.example>\r\nTo: jag@exempel.se\r\nSubject: Ärende {} om fakturan och lanseringen\r\nMessage-ID: <m{n}@x.example>\r\n{refs}Date: {day} {} 2025 {hour:02}:{:02}:00 +0100\r\nMIME-Version: 1.0\r\nContent-Type: {}\r\n\r\n",
        who % 90,
        n - n % 3,
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][month as usize - 1],
        n % 60,
        if files { "multipart/mixed; boundary=x" } else { "text/html; charset=utf-8" },
    );
    let mut raw = header.clone().into_bytes();
    if files {
        raw.extend(b"--x\r\nContent-Type: text/html; charset=utf-8\r\n\r\n");
    }
    let words = ["mötet", "lampan", "kajen", "Umeå", "avtalet", "sommar", "bygget", "kvitto", "tåget", "resan"];
    for i in 0..60 {
        raw.extend(
            format!(
                "<p>Rad {i} om {} och {} nummer {}.</p>\r\n",
                words[((n + i) % 10) as usize],
                words[((n / 7 + i) % 10) as usize],
                n * 7 + i
            )
            .bytes(),
        );
    }
    if files {
        let (mime, end) = if n.is_multiple_of(2) { ("application/pdf", "pdf") } else { ("image/png", "png") };
        let part = format!("--x\r\nContent-Type: {mime}\r\nContent-Disposition: attachment; filename=\"fil {n}.{end}\"\r\n\r\nabc\r\n");
        raw.extend(format!("{part}{part}--x--\r\n").bytes());
    }
    let flags = Flags { seen: !n.is_multiple_of(9), starred: n.is_multiple_of(50), answered: false };
    (Arrived { uid: n + 1, flags, draft: false, size: raw.len() as u64, header: header.into_bytes(), received: 1_750_000_000 }, raw)
}

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    println!("{:>9.1} ms  {what}", t.elapsed().as_secs_f64() * 1000.0);
    r
}

#[test]
#[ignore = "takes a minute"]
fn a_large_box() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("mail.db");
    let key = "ab".repeat(32);
    let (s, _) = Store::open(&file, &key).unwrap();
    let a = s.add_account(Provider::Google, "jag@exempel.se", "Jag").unwrap();
    s.set_folders(
        a,
        &[
            ("INBOX".into(), "Inkorg".into(), Role::Inbox),
            ("All".into(), "Alla".into(), Role::Archive),
            ("Trash".into(), "Trash".into(), Role::Trash),
        ],
    )
    .unwrap();
    let f = |r| s.folder_of(a, r).unwrap().unwrap();
    let (inbox, archive) = (f(Role::Inbox), f(Role::Archive));
    let letters: Vec<_> = (0..ALL).map(letter).collect();
    timed("all heads come, to two folders", || {
        for part in letters.chunks(75) {
            let v: Vec<Arrived> = part.iter().map(|l| l.0.clone()).collect();
            s.arrived(inbox, &v).unwrap();
            s.arrived(archive, &v).unwrap();
        }
    });
    let ids: Vec<i64> = s.wordless(a, 1 << 30, ALL as usize).unwrap().into_iter().map(|w| w.0).collect();
    timed("the words of 2000", || {
        for id in &ids[..2000] {
            let m = s.message(*id).unwrap().unwrap();
            s.set_body(*id, &letters[m.uid.unwrap() as usize - 1].1).unwrap();
        }
    });
    timed("the words of the rest", || {
        for id in &ids[2000..] {
            let m = s.message(*id).unwrap().unwrap();
            s.set_body(*id, &letters[m.uid.unwrap() as usize - 1].1).unwrap();
        }
    });
    println!("{:>9} MB  file", std::fs::metadata(&file).unwrap().len() / 1_000_000);
    drop(s);
    let (s, _) = timed("open", || Store::open(&file, &key).unwrap());
    for i in 0..2 {
        println!("-- {i}");
        let list = |f: &Filter| s.list(f).unwrap().len();
        let first = Filter::new(View::Role(Role::Inbox));
        timed("the inbox", || list(&first));
        timed("the inbox, one kind", || list(&Filter { category: Some(kuvert_core::message::Category::ALL[0]), ..first.clone() }));
        timed("unread", || list(&Filter { unread: true, ..first.clone() }));
        timed("the archive, 2000 rows", || list(&Filter { limit: 2000, ..Filter::new(View::Role(Role::Archive)) }));
        timed("stars", || list(&Filter::new(View::Starred)));
        for q in ["lampan", "fakt", "från:person avtalet", "nummer 12345"] {
            timed(q, || list(&Filter { query: Query::parse(q), ..Filter::new(View::Everywhere) }));
        }
        timed("files", || assert_eq!(s.files(None, Sort::All, "", 60).unwrap().len(), 60));
        timed("files, pictures of one", || assert!(!s.files(Some(a), Sort::Pictures, "person 15 png", 60).unwrap().is_empty()));
        timed("files, none", || assert!(s.files(None, Sort::All, "finns inte", 60).unwrap().is_empty()));
        timed("counts", || s.counts().unwrap());
        timed("folders", || s.folders().unwrap());
        timed("wordless", || s.wordless(a, 400_000, 40).unwrap());
        timed("people", || s.people("per", 6).unwrap());
        timed("uids", || s.uids(inbox).unwrap());
        let marks: Vec<_> = (0..ALL / 10).map(|n| (n + 1, Flags { seen: i == 0, starred: false, answered: false })).collect();
        timed("4000 marks change", || s.flags_now(inbox, &marks).unwrap());
        let row = &s.list(&first).unwrap()[5];
        timed("a conversation", || s.thread(row.thread).unwrap());
        timed("known", || s.known(&s.message(row.messages[0]).unwrap().unwrap()).unwrap());
        timed("archive one", || s.move_to(&row.messages, Role::Trash, 5).unwrap());
    }
}
