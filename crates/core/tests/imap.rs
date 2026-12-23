//! The engine against a server that does what the real ones do now and then,
//! and Dovecot never: says no, ends in the middle of an answer, or keeps
//! everything in one place as Gmail does. Run with --features test-server.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kuvert_core::config::Client;
use kuvert_core::engine::{Command, Engine, Event, State};
use kuvert_core::oauth::{LoggedIn, Tokens};
use kuvert_core::provider::Provider;
use kuvert_core::query::Query;
use kuvert_core::secrets::Secrets;
use kuvert_core::store::{Filter, Role, Row, Store, View};
use kuvert_core::when;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::UnboundedReceiver;

const ALL: &str = "[Gmail]/All Mail";
const INBOX: View = View::Role(Role::Inbox);

#[derive(Default)]
struct There {
    /// By folder and number: (message, its marks).
    folders: BTreeMap<String, BTreeMap<u32, (u32, String)>>,
    next: HashMap<String, u32>,
    validity: u32,
    /// "LIST" -> "NO sorry". "" ends the connection there.
    faults: HashMap<String, String>,
    /// Only ASCII in searches, as at Outlook.
    ascii: bool,
    /// All that was asked.
    said: Vec<String>,
}

impl There {
    fn put(&mut self, folder: &str, message: u32) -> u32 {
        let n = self.next.entry(folder.into()).or_insert(1);
        let uid = *n;
        *n += 1;
        self.folders.entry(folder.into()).or_default().insert(uid, (message, String::new()));
        uid
    }
}

fn raw(message: u32) -> String {
    format!(
        "Received: by mx; {message}\r\nFrom: Eva <eva@example.org>\r\nSubject: Nummer {message}\r\nMessage-ID: <{message}@example.org>\r\nDate: Tue, 22 Dec 2026 10:{:02}:00 +0100\r\n\r\nSegelbåten {message}\r\n",
        message % 60
    )
}

type World = Arc<Mutex<There>>;

async fn talk(world: World, s: TcpStream) -> Option<()> {
    let (r, mut w) = s.into_split();
    let mut r = BufReader::new(r);
    w.write_all(b"* OK hello\r\n").await.ok()?;
    let mut folder = String::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let line = line.trim_end().to_string();
        let (tag, command) = line.split_once(' ')?;
        let mut command = command.to_string();
        // Pieces that are sent by themselves
        while let Some(n) = command.strip_suffix('}').and_then(|c| c.rsplit_once('{')).and_then(|(_, n)| n.parse::<usize>().ok()) {
            w.write_all(b"+ go\r\n").await.ok()?;
            let mut piece = vec![0; n];
            r.read_exact(&mut piece).await.ok()?;
            let mut rest = String::new();
            r.read_line(&mut rest).await.ok()?;
            command = format!("{}{}{}", command, String::from_utf8(piece).ok()?, rest.trim_end());
        }
        let name = |c: &str| c.split('"').nth(1).unwrap_or_default().to_string();
        let kind = {
            let mut words = command.split(' ');
            let first = words.next()?.to_string();
            if first == "UID" { format!("UID {}", words.next()?) } else { first }
        };
        let fault = {
            let mut t = world.lock().unwrap();
            t.said.push(command.clone());
            t.faults.get(&kind).or(t.faults.get(&format!("{kind} {folder}"))).cloned()
        };
        if let Some(f) = fault {
            if f.is_empty() {
                // In the middle: something first, and then nothing more
                let _ = w.write_all(b"* LIST () \"/\" INBOX\r\n* 1 FETCH (UID 1 FLAGS ())\r\n").await;
                return None;
            }
            w.write_all(format!("{tag} {f}\r\n").as_bytes()).await.ok()?;
            continue;
        }
        let mut out = String::new();
        match kind.as_str() {
            "AUTHENTICATE" => {
                w.write_all(b"+ \r\n").await.ok()?;
                let mut token = String::new();
                r.read_line(&mut token).await.ok()?;
            }
            "CAPABILITY" => out.push_str("* CAPABILITY IMAP4rev1 IDLE MOVE UIDPLUS\r\n"),
            "LIST" => {
                for f in world.lock().unwrap().folders.keys() {
                    let a = match f.as_str() {
                        ALL => "\\All",
                        "[Gmail]/Trash" => "\\Trash",
                        _ => "",
                    };
                    out.push_str(&format!("* LIST ({a}) \"/\" \"{f}\"\r\n"));
                }
            }
            "SELECT" => {
                folder = name(&command);
                let t = world.lock().unwrap();
                out = format!(
                    "* {} EXISTS\r\n* OK [UIDVALIDITY {}] ok\r\n* OK [UIDNEXT {}] ok\r\n",
                    t.folders[&folder].len(),
                    t.validity,
                    t.next.get(&folder).unwrap_or(&1)
                );
            }
            "STATUS" => {
                let f = name(&command);
                let t = world.lock().unwrap();
                out = format!("* STATUS \"{f}\" (MESSAGES {} UIDNEXT {} UNSEEN 0)\r\n", t.folders[&f].len(), t.next.get(&f).unwrap_or(&1));
            }
            "FETCH" | "UID FETCH" => {
                let set = command.split(' ').nth(if kind == "FETCH" { 1 } else { 2 })?.to_string();
                let t = world.lock().unwrap();
                let all = &t.folders[&folder];
                let last = all.keys().last().copied().unwrap_or(0);
                for (seq, (uid, (m, flags))) in (1_u32..).zip(all) {
                    let n = if kind == "FETCH" { seq } else { *uid };
                    let within = set.split(',').any(|p| {
                        let (a, b) = p.split_once(':').unwrap_or((p, p));
                        let b = if b == "*" { last.max(n) } else { b.parse().unwrap() };
                        (a.parse::<u32>().unwrap()..=b).contains(&n)
                    });
                    if !within {
                        continue;
                    }
                    let raw = raw(*m);
                    let head = &raw[..raw.find("\r\n\r\n").unwrap() + 4];
                    out.push_str(&format!("* {seq} FETCH (UID {uid} FLAGS ({flags})"));
                    if command.contains("HEADER.FIELDS") {
                        out.push_str(&format!(
                            " RFC822.SIZE {} INTERNALDATE \"22-Dec-2026 10:00:00 +0100\" BODY[HEADER.FIELDS (FROM)] {{{}}}\r\n{head}",
                            raw.len(),
                            head.len()
                        ));
                    } else if command.contains("BODY.PEEK[]") {
                        out.push_str(&format!(" BODY[] {{{}}}\r\n{raw}", raw.len()));
                    }
                    out.push_str(")\r\n");
                }
            }
            "UID SEARCH" => {
                let only = world.lock().unwrap().ascii && !command.is_ascii();
                if only {
                    let no = format!("{tag} NO [BADCHARSET (US-ASCII)] The specified charset is not supported.\r\n");
                    w.write_all(no.as_bytes()).await.ok()?;
                    continue;
                }
                let t = world.lock().unwrap();
                let id = command.split('<').nth(1).and_then(|s| s.split('@').next()).and_then(|n| n.parse::<u32>().ok());
                let hits: Vec<String> =
                    t.folders[&folder].iter().filter(|(_, (m, _))| id.is_none_or(|i| i == *m)).map(|(u, _)| u.to_string()).collect();
                out = format!("* SEARCH {}\r\n", hits.join(" "));
            }
            "UID MOVE" => {
                let uid: u32 = command.split(' ').nth(2)?.parse().ok()?;
                let to = name(&command);
                let mut t = world.lock().unwrap();
                if let Some((m, _)) = t.folders.get_mut(&folder)?.remove(&uid) {
                    // Gmail: it was there all the time, and only the label goes
                    if !t.folders[&to].values().any(|(x, _)| *x == m) {
                        t.put(&to, m);
                    }
                }
            }
            "IDLE" => {
                w.write_all(b"+ idling\r\n").await.ok()?;
                let before = world.lock().unwrap().folders[&folder].len();
                loop {
                    let mut line = String::new();
                    if let Ok(n) = tokio::time::timeout(Duration::from_millis(30), r.read_line(&mut line)).await {
                        if n.ok()? == 0 {
                            return None;
                        }
                        break;
                    }
                    let now = world.lock().unwrap().folders[&folder].len();
                    if now != before {
                        w.write_all(format!("* {now} EXISTS\r\n").as_bytes()).await.ok()?;
                        let mut line = String::new();
                        r.read_line(&mut line).await.ok()?;
                        break;
                    }
                }
            }
            _ => {}
        }
        w.write_all(format!("{out}{tag} OK done\r\n").as_bytes()).await.ok()?;
    }
}

/// The login service, that says yes to everything.
async fn new_token(s: TcpStream) -> std::io::Result<()> {
    let mut s = BufReader::new(s);
    let mut long = 0;
    loop {
        let mut line = String::new();
        s.read_line(&mut line).await?;
        if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
            long = n.trim().parse().unwrap();
        }
        if line.trim().is_empty() {
            break;
        }
    }
    s.read_exact(&mut vec![0; long]).await?;
    let b = r#"{"access_token":"a","token_type":"Bearer","expires_in":3600}"#;
    let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close";
    s.write_all(format!("{head}\r\nContent-Length: {}\r\n\r\n{b}", b.len()).as_bytes()).await?;
    s.shutdown().await
}

struct Try {
    world: World,
    store: Store,
    engine: Engine,
    rx: UnboundedReceiver<Event>,
    me: i64,
}

/// The provider is found by a variable for the whole process, so there is one
/// server, and the world behind it changes.
async fn begin(world: World, p: Provider, store: Option<Store>) -> Try {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let login = http.local_addr().unwrap().port();
    // Safety: the tests in this file are one, and nothing else reads it now
    unsafe { std::env::set_var("KUVERT_TEST_SERVER", format!("{login},{port},9")) };
    tokio::spawn(async move {
        while let Ok((s, _)) = http.accept().await {
            tokio::spawn(new_token(s));
        }
    });
    let w = world.clone();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(talk(w.clone(), s));
        }
    });
    let store = store.unwrap_or_else(|| Store::memory().unwrap());
    let (mut engine, rx) = Engine::new(store.clone(), Secrets::open().await.unwrap());
    let tokens = Tokens { access: "a".to_string().into(), refresh: Some("r".to_string().into()), expires: when::now() + 9999 };
    let login = LoggedIn { provider: p, email: "sam@example.com".into(), name: "Sam".into(), tokens };
    let me = engine.add(login, Client { client_id: "x".into(), client_secret: String::new() }).await.unwrap();
    Try { world, store, engine, rx, me }
}

impl Try {
    async fn until(&mut self, what: &str, mut f: impl FnMut(&Event) -> bool) -> Event {
        let find = async {
            loop {
                let e = self.rx.recv().await.expect("the engine ended");
                if f(&e) {
                    return e;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(15), find).await.unwrap_or_else(|_| {
            let said = self.world.lock().unwrap().said.clone();
            panic!("never came: {what}: {:?}", &said[said.len().saturating_sub(30)..])
        })
    }

    async fn online(&mut self) {
        self.until("online", |e| matches!(e, Event::State(_, State::Online))).await;
    }

    async fn soon(&self, what: &str, mut f: impl FnMut(&Store) -> bool) {
        for _ in 0..150 {
            if f(&self.store) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never so: {what}: {:?}", self.world.lock().unwrap().said);
    }

    fn list(&self, v: View) -> Vec<Row> {
        self.store.list(&Filter::new(v)).unwrap()
    }

    fn fault(&self, command: &str, answer: Option<&str>) {
        let mut w = self.world.lock().unwrap();
        match answer {
            Some(a) => w.faults.insert(command.into(), a.into()),
            None => w.faults.remove(command),
        };
    }

    /// As after the network has been away.
    async fn again(&mut self) {
        let account = self.store.accounts().unwrap().into_iter().find(|a| a.id == self.me).unwrap();
        self.engine.start(account, Client { client_id: "x".into(), client_secret: String::new() });
    }
}

fn world(folders: &[&str]) -> World {
    let mut t = There { validity: 7, ..There::default() };
    for f in folders {
        t.folders.insert((*f).into(), BTreeMap::new());
    }
    Arc::new(Mutex::new(t))
}

#[tokio::test]
async fn when_things_go_wrong() {
    a_no_is_not_nothing().await;
    two_after_each_other().await;
    a_no_in_a_folder_of_ones_own().await;
    archived_at_gmail().await;
    numbers_that_begin_again().await;
    letters_that_outlook_does_not_know().await;
}

async fn a_no_is_not_nothing() {
    let w = world(&["INBOX", "Archive", "Trash"]);
    for m in 1..=5 {
        w.lock().unwrap().put("INBOX", m);
    }
    let mut t = begin(w, Provider::Google, None).await;
    t.online().await;
    assert_eq!(t.list(INBOX).len(), 5);
    let one = t.list(INBOX)[0].messages.clone();
    t.store.snooze(&one, Some(when::now() + 9999)).unwrap();
    for (command, answer) in [
        ("LIST", "BAD User is authenticated but not connected."),
        ("LIST", ""),
        ("SELECT", "NO [UNAVAILABLE] later"),
        ("SELECT", ""),
        ("UID FETCH", "NO [THROTTLED] later"),
        ("UID FETCH", ""),
        ("CAPABILITY", ""),
    ] {
        t.fault(command, Some(answer));
        let before = t.world.lock().unwrap().said.len();
        t.again().await;
        // Until it has been answered so, and what came of it is done
        for _ in 0..100 {
            if t.world.lock().unwrap().said[before..].iter().any(|s| s.starts_with(command)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(t.list(INBOX).len(), 4, "{command} {answer}");
        assert_eq!(t.list(View::Snoozed).len(), 1, "{command} {answer}");
        t.fault(command, None);
    }
    // A mark that the server refuses is tried again, and not taken for done
    t.again().await;
    t.online().await;
    t.fault("UID STORE", Some("NO [THROTTLED] later"));
    t.store.mark(&t.list(INBOX)[0].messages, true, true).unwrap();
    t.engine.tell(t.me, Command::Work);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(t.store.next_op(t.me).unwrap().is_some());
}

async fn archived_at_gmail() {
    let w = world(&["INBOX", ALL, "[Gmail]/Trash", "Archive"]);
    for m in 1..=3 {
        w.lock().unwrap().put(ALL, m);
        w.lock().unwrap().put("INBOX", m);
    }
    let mut t = begin(w, Provider::Google, None).await;
    t.online().await;
    // The user's own label with that name is not where all the mail is
    let all = t.store.folders().unwrap();
    assert_eq!(all.iter().find(|f| f.role == Role::Archive).unwrap().name, ALL);
    let archive = View::Role(Role::Archive);
    assert_eq!((t.list(INBOX).len(), t.list(archive).len()), (3, 3));
    let one = t.list(INBOX)[0].messages.clone();
    t.store.move_to(&one, Role::Archive, 0).unwrap();
    t.engine.tell(t.me, Command::Work);
    t.soon("no work left", |s| s.next_op(t.me).unwrap().is_none()).await;
    // One, and not one more that the server knows nothing of
    let folder = t.store.folder_of(t.me, Role::Archive).unwrap().unwrap();
    let unread = |s: &Store| s.folders().unwrap().into_iter().find(|f| f.id == folder).unwrap().unread;
    t.soon("one of each", |s| unread(s) == 3).await;
    assert_eq!((t.list(INBOX).len(), t.list(archive).len()), (2, 3));

    // Something comes while other things are done: seen all the same
    t.online().await;
    t.world.lock().unwrap().put("INBOX", 9);
    t.until("the new one", |e| matches!(e, Event::New(_))).await;
    assert_eq!(t.list(INBOX).len(), 3);
}

/// Two are on their way to the trash for good when the server begins to count
/// again. The numbers are others' now, which are not to be touched.
async fn numbers_that_begin_again() {
    let w = world(&["INBOX", "Archive", "[Gmail]/Trash"]);
    for m in 1..=4 {
        w.lock().unwrap().put("[Gmail]/Trash", m);
    }
    let mut t = begin(w, Provider::Microsoft, None).await;
    t.online().await;
    let trash = View::Role(Role::Trash);
    assert_eq!(t.list(trash).len(), 4);
    let two: Vec<i64> =
        t.list(trash).into_iter().filter(|r| ["Nummer 1", "Nummer 2"].contains(&r.subject.as_str())).flat_map(|r| r.messages).collect();
    t.store.delete(&two).unwrap();
    {
        let mut w = t.world.lock().unwrap();
        w.validity = 8;
        w.next.clear();
        w.folders.insert("[Gmail]/Trash".into(), BTreeMap::new());
        for m in [3, 4, 1, 2] {
            w.put("[Gmail]/Trash", m);
        }
        w.said.clear();
    }
    t.again().await;
    t.online().await;
    t.soon("no work left", |s| s.next_op(t.me).unwrap().is_none()).await;
    let said = t.world.lock().unwrap().said.clone();
    let mut gone: Vec<&str> = said.iter().filter_map(|s| s.strip_prefix("UID EXPUNGE ")).collect();
    gone.sort_unstable();
    assert_eq!(gone, ["3", "4"]);
}

async fn letters_that_outlook_does_not_know() {
    let w = world(&["INBOX"]);
    w.lock().unwrap().ascii = true;
    for m in 1..=310 {
        w.lock().unwrap().put("INBOX", m);
    }
    let mut t = begin(w, Provider::Microsoft, None).await;
    t.online().await;
    // Only the newest are here
    assert!(t.store.floor(t.store.folder_of(t.me, Role::Inbox).unwrap().unwrap()).unwrap() > 1);
    t.engine.tell(t.me, Command::Search(Box::new(Query::parse("segelbåten"))));
    let e = t.until("an answer", |e| matches!(e, Event::Searched(..))).await;
    assert!(matches!(e, Event::Searched(_, Ok(_))), "{e:?}");
    assert!(t.world.lock().unwrap().said.iter().any(|s| s == "UID SEARCH TEXT \"segelb\""));
    t.engine.tell(t.me, Command::Search(Box::new(Query::parse("möte"))));
    let e = t.until("an answer", |e| matches!(e, Event::Searched(..))).await;
    assert!(matches!(e, Event::Searched(_, Err(_))), "{e:?}");
}

async fn two_after_each_other() {
    let w = world(&["INBOX", "Archive", "Trash"]);
    for m in 1..=3 {
        w.lock().unwrap().put("INBOX", m);
    }
    let mut t = begin(w, Provider::Microsoft, None).await;
    t.online().await;
    // The first goes while the second still waits, and the inbox is looked
    // through between them
    for (n, patience) in [("Nummer 1", 1), ("Nummer 2", 3)] {
        let row = t.list(INBOX).into_iter().find(|r| r.subject == n).unwrap();
        t.store.move_to(&row.messages, Role::Archive, patience).unwrap();
        t.engine.tell(t.me, Command::Work);
    }
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        let now: Vec<String> = t.list(INBOX).into_iter().map(|r| r.subject).collect();
        assert_eq!(now, ["Nummer 3"], "{:?}", start.elapsed());
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(t.list(View::Role(Role::Archive)).len(), 2);
}

async fn a_no_in_a_folder_of_ones_own() {
    let w = world(&["INBOX", "Projekt"]);
    w.lock().unwrap().put("INBOX", 1);
    let mut t = begin(w, Provider::Microsoft, None).await;
    t.online().await;
    let id = t.store.folders().unwrap().into_iter().find(|f| f.name == "Projekt").unwrap().id;
    tokio::time::sleep(Duration::from_millis(500)).await;
    t.world.lock().unwrap().put("Projekt", 50);
    t.fault("UID FETCH Projekt", Some("NO [THROTTLED] later"));
    t.engine.tell(t.me, Command::Sync);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(t.list(View::Folder(id)).is_empty());
    t.fault("UID FETCH Projekt", None);
    t.engine.tell(t.me, Command::Sync);
    let start = std::time::Instant::now();
    while t.list(View::Folder(id)).is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5), "it is never looked for again");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
