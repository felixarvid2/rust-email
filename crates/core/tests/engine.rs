//! The engine against real servers on this computer: tests/servers.py, with
//! Dovecot for IMAP. Run with --features test-server.

use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command as Process, Stdio};
use std::time::Duration;

use kuvert_core::address::Address;
use kuvert_core::compose::Draft;
use kuvert_core::config::Client;
use kuvert_core::engine::{Command, Engine, Event, State};
use kuvert_core::oauth::Login;
use kuvert_core::provider::Provider;
use kuvert_core::query::Query;
use kuvert_core::secrets::{Secrets, login_name};
use kuvert_core::store::{Filter, Role, Row, Store, View};
use kuvert_core::{message, when};
use tokio::sync::mpsc::UnboundedReceiver;

struct Servers {
    process: Child,
    http: u16,
    mail: std::path::PathBuf,
    log: tempfile::NamedTempFile,
}

impl Drop for Servers {
    fn drop(&mut self) {
        // Closing its input is what it listens for
        drop(self.process.stdin.take());
        let _ = self.process.wait();
    }
}

fn servers() -> Servers {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/servers.py");
    let log = tempfile::NamedTempFile::new().unwrap();
    let mut process = Process::new("python3")
        .arg(script)
        .arg("--log")
        .arg(log.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("python3");
    let mut lines = BufReader::new(process.stdout.take().unwrap()).lines();
    let ports = lines.next().expect("the servers did not start").unwrap().split_once('=').unwrap().1.to_string();
    let mail = lines.next().unwrap().unwrap().split_once('=').unwrap().1.into();
    // Safety: before any other thread has been started
    unsafe { std::env::set_var("KUVERT_TEST_SERVER", &ports) };
    Servers { process, http: ports.split(',').next().unwrap().parse().unwrap(), mail, log }
}

/// The browser: goes where it is sent.
async fn browse(url: &str) {
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let page = http.get(url).send().await.unwrap().text().await.unwrap();
    assert!(page.contains("Kuvert"), "{page}");
}

async fn log_in(p: Provider, other: bool) -> (kuvert_core::oauth::LoggedIn, Client) {
    let client = Client { client_id: p.word().into(), client_secret: String::new() };
    let l = Login::start(p, client.clone(), None, other).await.unwrap();
    let url = l.url.clone();
    let (done, ()) = tokio::join!(l.finish(), browse(&url));
    (done.unwrap(), client)
}

async fn until(rx: &mut UnboundedReceiver<Event>, what: &str, mut f: impl FnMut(&Event) -> bool) -> Event {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let e = rx.recv().await.expect("the engine ended");
            if f(&e) {
                return e;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never came: {what}"))
}

async fn online(rx: &mut UnboundedReceiver<Event>) {
    until(rx, "online", |e| matches!(e, Event::State(_, State::Online))).await;
}

fn list(s: &Store, v: View) -> Vec<Row> {
    s.list(&Filter::new(v)).unwrap()
}

fn find(s: &Store, v: View, subject: &str) -> Option<Row> {
    list(s, v).into_iter().find(|r| r.subject == subject)
}

fn on_disk(s: &Servers, folder: &str) -> Vec<String> {
    let d = s.mail.join("sam@example.com/Maildir").join(folder);
    let mut v = vec![];
    for p in ["new", "cur"] {
        v.extend(std::fs::read_dir(d.join(p)).into_iter().flatten().map(|f| f.unwrap().file_name().into_string().unwrap()));
    }
    v
}

/// Looks until it is so.
async fn soon(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..150 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never so: {what}");
}

const INBOX: View = View::Role(Role::Inbox);

#[test]
fn from_login_to_logout() {
    let servers = servers();
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(story(&servers));
}

async fn story(servers: &Servers) {
    let store = Store::memory().unwrap();
    let secrets = Secrets::open().await.unwrap();
    let (mut engine, mut rx) = Engine::new(store.clone(), secrets.clone());

    // ── The first time
    let (l, client) = log_in(Provider::Google, false).await;
    assert_eq!((l.email.as_str(), l.name.as_str()), ("sam@example.com", "Sam Ek"));
    let me = engine.add(l, client).await.unwrap();
    online(&mut rx).await;
    let v = list(&store, INBOX);
    assert_eq!(v.iter().map(|r| r.subject.as_str()).collect::<Vec<_>>(), ["Middag på fredag?", "Rapporten", "Rea"]);
    let dinner = &v[0];
    assert_eq!((dinner.count, dinner.unread, dinner.answered), (2, true, true));
    assert_eq!(dinner.preview, "Ja gärna!");
    assert!(v[1].files && !v[2].unread);
    let m = store.thread(v[1].thread).unwrap().remove(0);
    let body = message::body(&store.body(m.id).unwrap().unwrap());
    assert_eq!(body.attachments[0].name, "rapport.pdf");
    assert_eq!(m.head.auth, message::Auth::Pass);
    let folders = store.folders().unwrap();
    assert!(folders.iter().any(|f| f.title == "Kvitton" && f.role == Role::Other) && store.folder_of(me, Role::Archive).unwrap().is_some());

    // ── Read, starred, archived: there too
    store.mark(&v[1].messages, false, true).unwrap();
    store.mark(&v[1].messages, true, true).unwrap();
    let undo = store.move_to(&dinner.messages, Role::Archive, 1).unwrap();
    engine.tell(me, Command::Work);
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Still there, since it can be taken back
    assert_eq!(on_disk(servers, ".Archive").len(), 1);
    soon("marked there", || on_disk(servers, "").iter().any(|f| f.ends_with(":2,FS"))).await;
    store.undo(&undo).unwrap();
    assert!(find(&store, INBOX, "Middag på fredag?").is_some());
    store.move_to(&dinner.messages, Role::Archive, 0).unwrap();
    engine.tell(me, Command::Work);
    soon("archived there", || (on_disk(servers, ".Archive").len(), on_disk(servers, "").len()) == (2, 2)).await;
    soon("its number", || store.message(dinner.messages[0]).unwrap().unwrap().uid.is_some()).await;
    // And it has its number there, so that more can be done with it
    let m = store.message(dinner.messages[0]).unwrap().unwrap();
    assert_eq!(m.role, Role::Archive);
    assert_eq!(list(&store, View::Role(Role::Archive)).len(), 2);

    // ── To the trash and gone
    let rea = v[2].messages.clone();
    store.move_to(&rea, Role::Trash, 0).unwrap();
    store.delete(&rea).unwrap();
    engine.tell(me, Command::Work);
    soon("gone from the inbox there", || on_disk(servers, "").len() == 1).await;
    soon("gone from the trash there", || on_disk(servers, ".Trash").is_empty()).await;
    assert!(find(&store, View::Role(Role::Trash), "Rea").is_none());

    // ── A draft can be gone on with elsewhere, and is there only once
    let there = || -> Vec<String> {
        let d = servers.mail.join("sam@example.com/Maildir/.Drafts");
        on_disk(servers, ".Drafts").iter().filter_map(|n| std::fs::read_to_string(d.join("cur").join(n)).ok()).collect()
    };
    let mut d = Draft { to: "Bo <bo@example.net>, ann".into(), bcc: "dold@example.net".into(), ..Draft::default() };
    (d.subject, d.body) = ("Ett utkast".into(), "Forsta".into());
    let draft = store.save_draft(None, me, &d).unwrap();
    engine.tell(me, Command::Work);
    until(&mut rx, "quiet", |e| matches!(e, Event::State(_, State::Online))).await;
    assert!(there().is_empty(), "it is still being written");
    for body in ["Forsta", "Andra"] {
        d.body = body.into();
        assert_eq!(store.save_draft(Some(draft), me, &d).unwrap(), draft);
        assert!(store.put_down(draft).unwrap());
        engine.tell(me, Command::Work);
        until(&mut rx, "the draft there", |e| *e == Event::Kept(draft)).await;
        let v = there();
        assert!(v.len() == 1 && v[0].contains(body) && v[0].contains("Bcc: dold@example.net") && !v[0].contains("ann"), "{v:?}");
        assert!(!store.put_down(draft).unwrap(), "it is there as it is");
        let v = store.drafts().unwrap();
        assert!(v.len() == 1 && !v[0].elsewhere && v[0].draft.to.contains("ann"), "{v:?}");
    }
    assert!(on_disk(servers, ".Trash").is_empty());
    // Changed on the phone: what is there counts
    let old = &on_disk(servers, ".Drafts")[0];
    let dir = servers.mail.join("sam@example.com/Maildir/.Drafts/cur");
    let phone = there()[0].replace("Andra", "Tredje").replace("Message-ID: <", "Message-ID: <phone");
    std::fs::remove_file(dir.join(old)).unwrap();
    std::fs::write(dir.join("1.phone.x:2,DS"), phone).unwrap();
    engine.tell(me, Command::Sync);
    soon("the one from the phone", || store.drafts().unwrap().iter().map(|d| d.elsewhere).collect::<Vec<_>>() == [true]).await;
    // Gone on with here, and sent: nothing is left of it there
    let id = store.list(&Filter::new(View::Folder(store.folder_of(me, Role::Drafts).unwrap().unwrap()))).unwrap()[0].messages[0];
    engine.tell(me, Command::Body(id));
    until(&mut rx, "its words", |e| *e == Event::Body(id)).await;
    let mut d = store.draft_from(id).unwrap().unwrap();
    assert!(d.body.contains("Tredje") && d.bcc == "dold@example.net", "{d:?}");
    d.bcc = String::new();
    let draft = store.save_draft(None, me, &d).unwrap();
    store.put_down(draft).unwrap();
    engine.tell(me, Command::Work);
    until(&mut rx, "the draft there", |e| *e == Event::Kept(draft)).await;
    soon("the one from the phone in the trash", || (there().len(), on_disk(servers, ".Trash").len()) == (1, 1)).await;
    let b = d.build(&Address::new("Sam Ek", "sam@example.com")).unwrap();
    let id = store.send_saved(Some(draft), me, &d, &b, when::now()).unwrap();
    assert!(store.drafts().unwrap().is_empty());
    engine.tell(me, Command::Work);
    until(&mut rx, "the draft sent", |e| *e == Event::Sent(id)).await;
    soon("no draft there", || there().is_empty() && on_disk(servers, ".Trash").len() == 1).await;
    assert!(store.drafts().unwrap().is_empty());

    // ── Sent: to oneself and to another, one hidden
    let d = Draft {
        to: "Sam <sam@example.com>".into(),
        cc: "Bo <bo@example.net>".into(),
        bcc: "dold@example.net".into(),
        subject: "Hälsning från mig".into(),
        body: ".\n.en punkt först".into(),
        ..Draft::default()
    };
    let b = d.build(&Address::new("Sam Ek", "sam@example.com")).unwrap();
    let id = store.send(me, &d, &b, when::now()).unwrap();
    engine.tell(me, Command::Work);
    until(&mut rx, "sent", |e| *e == Event::Sent(id)).await;
    soon("in the inbox and among the sent", || {
        find(&store, INBOX, "Hälsning från mig").is_some() && find(&store, View::Role(Role::Sent), "Hälsning från mig").is_some()
    })
    .await;

    // ── Something comes while nobody does anything: told of at once
    online(&mut rx).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let raw = "From: Bo <bo@example.net>\r\nSubject: Brådskande\r\nMessage-ID: <b@example.net>\r\n\r\nRing!\r\n";
    let maildir = servers.mail.join("sam@example.com/Maildir");
    std::fs::write(maildir.join("tmp/x"), raw).unwrap();
    std::fs::rename(maildir.join("tmp/x"), maildir.join("new/1.x.y")).unwrap();
    let new = until(&mut rx, "new mail", |e| matches!(e, Event::New(_))).await;
    let Event::New(ids) = new else { unreachable!() };
    assert_eq!(store.message(ids[0]).unwrap().unwrap().head.subject, "Brådskande");
    let log = std::fs::read_to_string(servers.log.path()).unwrap();
    let sent = log.lines().filter_map(|l| l.strip_prefix("sent: ")).find(|l| l.contains("dold@")).unwrap();
    assert!(sent.contains("dold@example.net\"]") && !sent.to_lowercase().contains("bcc"), "{sent}");
    // Not what the computer is called
    assert!(log.contains("[127.0.0.1]"), "{log}");
    assert!(store.outbox().unwrap().is_empty());

    // ── To somebody who does not exist: the user is told, once
    let d = Draft { to: "nobody@example.net".into(), subject: "x".into(), body: "x".into(), ..Draft::default() };
    let b = d.build(&Address::new("Sam Ek", "sam@example.com")).unwrap();
    let id = store.send(me, &d, &b, when::now()).unwrap();
    engine.tell(me, Command::Work);
    until(&mut rx, "not sent", |e| matches!(e, Event::NotSent(n, why) if *n == id && why.contains("does not exist"))).await;
    assert!(store.outbox().unwrap()[0].error.is_some());
    store.unsend(id).unwrap();

    // ── The token runs out in the middle: a new one, and the user sees nothing
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    http.post(format!("http://127.0.0.1:{}/forget", servers.http)).send().await.unwrap();
    let id = store
        .send(
            me,
            &Draft::default(),
            &Draft { to: "bo@example.net".into(), body: "igen".into(), ..Draft::default() }
                .build(&Address::new("", "sam@example.com"))
                .unwrap(),
            when::now(),
        )
        .unwrap();
    engine.tell(me, Command::Work);
    until(&mut rx, "sent with a new token", |e| *e == Event::Sent(id)).await;

    // ── Looked for on the server
    let q = Query::parse("segelbåten");
    assert_eq!(store.list(&Filter { query: q.clone(), ..Filter::new(View::Everywhere) }).unwrap().len(), 1);
    engine.tell(me, Command::Search(Box::new(q)));
    assert_eq!(until(&mut rx, "an answer", |e| matches!(e, Event::Searched(..))).await, Event::Searched(me, Ok(0)));

    // ── A folder that was not there, and one that the server will not have
    engine.tell(me, Command::NewFolder("Räkningar & kvitton".into()));
    soon("a new folder", || store.folders().unwrap().iter().any(|f| f.title == "Räkningar & kvitton" && f.role == Role::Other)).await;
    engine.tell(me, Command::NewFolder("Räkningar & kvitton".into()));
    until(&mut rx, "a refusal", |e| matches!(e, Event::Refused(_))).await;

    // ── Another account beside the first
    let (l, client) = log_in(Provider::Microsoft, false).await;
    let other = engine.add(l, client).await.unwrap();
    until(&mut rx, "the other online", |e| *e == Event::State(other, State::Online)).await;
    assert!(find(&store, INBOX, "Till hotmail").is_some_and(|r| r.account == other));
    assert_eq!(store.list(&Filter { account: Some(me), ..Filter::new(INBOX) }).unwrap().len(), 3);

    // ── One that may not send as usual: first the user is asked to log in
    // again, and then it goes the other way
    http.post(format!("http://127.0.0.1:{}/close", servers.http)).body("sam.ek@hotmail.example").send().await.unwrap();
    let d = Draft {
        to: "Bo <bo@example.net>".into(),
        subject: "Andra vägen".into(),
        body: "Räksmörgås".into(),
        remind: Some(2),
        ..Draft::default()
    };
    let b = d.build(&Address::new("Sam Ek", "sam.ek@hotmail.example")).unwrap();
    let id = store.send(other, &d, &b, when::now()).unwrap();
    engine.tell(other, Command::Work);
    until(&mut rx, "that it is closed", |e| *e == Event::NoSmtp(other)).await;
    until(&mut rx, "not sent", |e| matches!(e, Event::NotSent(n, _) if *n == id)).await;
    let (l, client) = log_in(Provider::Microsoft, true).await;
    assert_eq!(engine.add(l, client).await.unwrap(), other);
    until(&mut rx, "sent the other way", |e| *e == Event::Sent(id)).await;
    let log = std::fs::read_to_string(servers.log.path()).unwrap();
    assert!(log.lines().any(|l| l == "other way"));
    soon("among the sent", || find(&store, View::Role(Role::Sent), "Andra vägen").is_some()).await;
    // The server has called it something else, and it is still waited for
    soon("a reminder", || {
        let r = find(&store, View::Role(Role::Sent), "Andra vägen").unwrap();
        store.message(r.messages[0]).unwrap().unwrap().snoozed.is_some()
    })
    .await;
    // One that somebody would get in secret does not go at all
    let d = Draft { bcc: "dold@example.net".into(), ..d };
    let b = d.build(&Address::new("Sam Ek", "sam.ek@hotmail.example")).unwrap();
    let id = store.send(other, &d, &b, when::now()).unwrap();
    engine.tell(other, Command::Work);
    until(&mut rx, "why not", |e| matches!(e, Event::NotSent(n, _) if *n == id)).await;
    store.unsend(id).unwrap();

    // ── Begun again with what is kept: nothing is new, all is there
    drop(engine);
    let (mut engine, mut rx) = Engine::new(store.clone(), secrets.clone());
    let account = store.accounts().unwrap().remove(0);
    let before = list(&store, INBOX).len();
    engine.start(account.clone(), Client { client_id: "google".into(), client_secret: String::new() });
    let e = until(&mut rx, "online again", |e| matches!(e, Event::State(_, State::Online) | Event::New(_))).await;
    assert_eq!((e, list(&store, INBOX).len()), (Event::State(me, State::Online), before));

    // ── Logged out: the token is of no use to anybody
    let refresh = secrets.get(&login_name(&account.email)).await.unwrap().unwrap();
    engine.remove(&account).await.unwrap();
    assert!(secrets.get(&login_name(&account.email)).await.unwrap().is_none());
    let client = Client { client_id: "google".into(), client_secret: String::new() };
    assert!(matches!(kuvert_core::oauth::refresh(Provider::Google, &client, &refresh).await, Err(kuvert_core::oauth::Refused::Over(_))));
    assert!(store.accounts().unwrap().iter().all(|a| a.id == other));
}
