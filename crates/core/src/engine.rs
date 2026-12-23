//! What goes on behind the window: for each account one task that keeps the
//! mail here and on the server the same, and one that sends.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lettre::transport::smtp::Error as SmtpError;
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{AsyncSmtpConnection, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinHandle;

use crate::config::Client;
use crate::imap::{self, Conn, Fail, Wake};
use crate::message::Category;
use crate::oauth::{self, LoggedIn, Refused, Tokens};
use crate::provider::{Provider, Security};
use crate::query::Query;
use crate::secrets::{Secret, Secrets, login_name};
use crate::store::{self, Account, Given, Op, Outgoing, Role, Store, Waiting};
use crate::{compose, graph, tr, when};

const FOLDERS: usize = 40;
/// To connect and log in, and for each of the last words of a connection.
const SMTP_PATIENCE: Duration = Duration::from_secs(90);
/// How many are fetched the first time, and when older ones are asked for.
const PAGE: u32 = 300;
/// How many changes the server is asked for at once.
const TOGETHER: usize = 100;

#[derive(Clone, Copy, PartialEq)]
enum Does {
    /// Star or seen, on or off.
    Flag(bool, bool),
    Move(i64),
    Delete,
}

/// The same thing done with several.
struct Alike {
    folder: i64,
    validity: u32,
    does: Does,
    uids: Vec<u32>,
}
/// Those that are larger wait until they are opened.
const LARGE: u64 = 400_000;
/// One that is told of is fetched first, if it is smaller than this.
const SMALL: u64 = 300_000;
const HUGE: u64 = 80_000_000;
const AROUND: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Connecting,
    /// Mail is on its way.
    Busy,
    Online,
    Offline(String),
    /// Only the user can do something about it.
    Login(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    State(i64, State),
    /// Something in the list, the counts or the conversation is not the same.
    Changed,
    /// New in the inbox, for a notification.
    New(Vec<i64>),
    /// All of a message is here now.
    Body(i64),
    NoBody(i64, String),
    Sent(i64),
    /// A draft is among those on the server, or will not come there now.
    Kept(i64),
    NotSent(i64, String),
    /// The account may not send as usual: the user has to log in again and
    /// give leave for the other way.
    NoSmtp(i64),
    /// The server has looked; how many it found that were not here.
    Searched(i64, Result<usize, String>),
    /// All that is in a folder has come, or as much as could be got.
    Whole(i64),
    /// Something that the server would not do.
    Refused(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Look now.
    Sync,
    /// Something has been put in the line.
    Work,
    Body(i64),
    /// A folder is looked at.
    Folder(i64),
    Older(i64),
    /// All that is in a folder, as it is to be emptied.
    Whole(i64),
    Search(Box<Query>),
    NewFolder(String),
}

/// The login of an account, which both its tasks use.
struct Login {
    provider: Provider,
    email: String,
    client: Client,
    secrets: Secrets,
    tokens: Mutex<Option<Tokens>>,
}

impl Login {
    /// An access token that works for some time yet. `not`: one that the
    /// server has refused.
    async fn token(&self, not: Option<&Secret>) -> Result<Secret, Fail> {
        let mut t = self.tokens.lock().await;
        if let Some(t) = t.as_ref().filter(|t| t.expires > when::now() + 120 && not != Some(&t.access)) {
            return Ok(t.access.clone());
        }
        let name = login_name(&self.email);
        let kept = self.secrets.get(&name).await.map_err(Fail::Here)?;
        let Some(refresh) = kept else {
            return Err(Fail::Login(tr("Logga in igen.", "Log in again.").into()));
        };
        let new = oauth::refresh(self.provider, &self.client, &refresh).await.map_err(|r| match r {
            Refused::Over(s) => Fail::Login(s),
            Refused::Now(s) => Fail::Net(s),
        })?;
        if let Some(r) = new.refresh.as_ref().filter(|r| **r != refresh) {
            keep(&self.secrets, &self.email, r).await.map_err(Fail::Here)?;
        }
        let access = new.access.clone();
        *t = Some(new);
        Ok(access)
    }
}

impl Login {
    /// A token for the other way to send, or none if the user has not given
    /// leave for it.
    async fn other(&self, scope: &str) -> Result<Option<Secret>, Fail> {
        // Not at the same time as the ordinary, as both may change the kept one
        let _alone = self.tokens.lock().await;
        let Some(refresh) = self.secrets.get(&login_name(&self.email)).await.map_err(Fail::Here)? else { return Ok(None) };
        let new = match oauth::refresh_for(self.provider, &self.client, &refresh, scope).await {
            Ok(t) => t,
            Err(Refused::Over(_)) => return Ok(None),
            Err(Refused::Now(s)) => return Err(Fail::Net(s)),
        };
        if let Some(r) = new.refresh.as_ref().filter(|r| **r != refresh) {
            keep(&self.secrets, &self.email, r).await.map_err(Fail::Here)?;
        }
        Ok(Some(new.access))
    }
}

async fn keep(secrets: &Secrets, email: &str, refresh: &Secret) -> Result<(), String> {
    secrets.set(&login_name(email), &format!("Kuvert: {email}"), refresh).await
}

struct Running {
    commands: UnboundedSender<Command>,
    post: Arc<Notify>,
    tasks: [JoinHandle<()>; 2],
}

pub struct Engine {
    store: Store,
    secrets: Secrets,
    events: UnboundedSender<Event>,
    running: HashMap<i64, Running>,
}

impl Engine {
    pub fn new(store: Store, secrets: Secrets) -> (Self, UnboundedReceiver<Event>) {
        let (events, rx) = unbounded_channel();
        (Self { store, secrets, events, running: HashMap::new() }, rx)
    }

    /// Keeps a login that has just been made, and begins to use it.
    pub async fn add(&mut self, l: LoggedIn, client: Client) -> Result<i64, String> {
        let refresh = l.tokens.refresh.as_ref().ok_or("no refresh token")?;
        keep(&self.secrets, &l.email, refresh).await?;
        let id = self.store.add_account(l.provider, &l.email, &l.name)?;
        let account = self.store.accounts()?.into_iter().find(|a| a.id == id).ok_or("account")?;
        self.store.send_waiting(id)?;
        self.begin(account, client, Some(l.tokens));
        Ok(id)
    }

    pub fn start(&mut self, account: Account, client: Client) {
        self.begin(account, client, None);
    }

    fn begin(&mut self, account: Account, client: Client, tokens: Option<Tokens>) {
        self.stop(account.id);
        if let Err(e) = self.store.interrupted(account.id, &look_in_sent()) {
            let _ = self.events.send(Event::Refused(e));
        }
        let (commands, rx) = unbounded_channel();
        let post = Arc::new(Notify::new());
        let login = Arc::new(Login {
            provider: account.provider,
            email: account.email.clone(),
            client,
            secrets: self.secrets.clone(),
            tokens: Mutex::new(tokens),
        });
        let reader = Reader {
            account: account.id,
            login: login.clone(),
            store: self.store.clone(),
            events: self.events.clone(),
            commands: rx,
            known: false,
            held: None,
            rest: vec![],
            folders: HashMap::new(),
            no_drafts: false,
        };
        let sender = Sender {
            account: account.id,
            login,
            store: self.store.clone(),
            events: self.events.clone(),
            post: post.clone(),
            reader: commands.clone(),
        };
        self.running.insert(account.id, Running { commands, post, tasks: [tokio::spawn(reader.run()), tokio::spawn(sender.run())] });
    }

    pub fn tell(&self, account: i64, c: Command) {
        if let Some(r) = self.running.get(&account) {
            if c == Command::Work {
                r.post.notify_one();
            }
            let _ = r.commands.send(c);
        }
    }

    pub fn tell_all(&self, c: &Command) {
        for id in self.running.keys() {
            self.tell(*id, c.clone());
        }
    }

    pub fn stop(&mut self, account: i64) {
        if let Some(r) = self.running.remove(&account) {
            r.tasks.iter().for_each(JoinHandle::abort);
        }
    }

    /// Out of the program, the keyring and the provider's list of logins.
    pub async fn remove(&mut self, account: &Account) -> Result<(), String> {
        self.stop(account.id);
        let name = login_name(&account.email);
        // Whatever goes wrong with the keyring, the mail goes from here
        if let Ok(Some(refresh)) = self.secrets.get(&name).await {
            oauth::revoke(account.provider, &refresh).await;
        }
        let forgotten = self.secrets.remove(&name).await;
        self.store.remove_account(account.id)?;
        forgotten
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        for r in self.running.values() {
            r.tasks.iter().for_each(JoinHandle::abort);
        }
    }
}

// ── Reading ─────────────────────────────────────────────────────────────

struct Reader {
    account: i64,
    login: Arc<Login>,
    store: Store,
    events: UnboundedSender<Event>,
    commands: UnboundedReceiver<Command>,
    /// The inbox has been looked at before, so what comes now is new.
    known: bool,
    /// What the user asked for when the connection turned out to be dead.
    held: Option<Command>,
    /// Folders that all is asked for of, when nobody waits for anything else.
    rest: Vec<i64>,
    /// How the user's own folders looked when they were last looked through.
    folders: HashMap<i64, Vec<u32>>,
    /// What is put among the drafts cannot be found there again, so nothing
    /// more is.
    no_drafts: bool,
}

impl Reader {
    fn say(&self, e: Event) {
        let _ = self.events.send(e);
    }

    async fn run(mut self) {
        let mut tries = 0_u32;
        loop {
            self.say(Event::State(self.account, State::Connecting));
            let start = Instant::now();
            let again = self.held.is_some();
            let Err(f) = self.connected().await else { return };
            match self.held.take() {
                // The connection had died while nobody looked: at once with
                // a new one
                Some(c) if !again => {
                    self.held = Some(c);
                    continue;
                }
                Some(c) => self.no_answer(c, &f),
                None => {}
            }
            if start.elapsed() > Duration::from_secs(120) {
                tries = 0;
            }
            tries += 1;
            let wait = match &f {
                Fail::Login(s) => {
                    self.say(Event::State(self.account, State::Login(s.clone())));
                    Duration::from_secs(3600)
                }
                f => {
                    self.say(Event::State(self.account, State::Offline(f.words().into())));
                    Duration::from_secs(5 * 2_u64.pow(tries.min(6)))
                }
            };
            // Whatever the user does is a reason to try sooner, if it was
            // some time ago
            let until = tokio::time::Instant::now() + wait;
            loop {
                tokio::select! {
                    () = tokio::time::sleep_until(until) => break,
                    c = self.commands.recv() => match c {
                        None => return,
                        Some(Command::Sync) => { tries = 0; break }
                        Some(c) => self.no_answer(c, &f),
                    }
                }
            }
        }
    }

    fn no_answer(&self, c: Command, f: &Fail) {
        match c {
            Command::Body(id) => self.say(Event::NoBody(id, f.words().into())),
            Command::Search(_) => self.say(Event::Searched(self.account, Err(f.words().into()))),
            Command::NewFolder(_) => self.say(Event::Refused(f.words().into())),
            _ => {}
        }
    }

    async fn open(&self) -> Result<Conn, Fail> {
        let server = self.login.provider.endpoints().imap;
        let token = self.login.token(None).await?;
        match Conn::open(&server, &self.login.email, &token).await {
            Err(Fail::Login(_)) => {
                // It may have been taken back since it was made
                let token = self.login.token(Some(&token)).await?;
                Conn::open(&server, &self.login.email, &token).await.map_err(|f| match (f, self.login.provider) {
                    (Fail::Login(s), Provider::Microsoft) => Fail::Login(format!("{} ({s})", turned_off())),
                    (Fail::Login(s), Provider::Google) => Fail::Login(format!(
                        "{} ({s})",
                        tr("Gmail godtog inte inloggningen. Logga in igen.", "Gmail did not accept the login. Log in again.")
                    )),
                    (f, _) => f,
                })
            }
            r => r,
        }
    }

    /// Never returns Ok but when the program ends.
    async fn connected(&mut self) -> Result<(), Fail> {
        let mut c = self.open().await?;
        self.say(Event::State(self.account, State::Busy));
        self.store.begin_again(self.account)?;
        let folders = c.folders(self.login.provider).await.map_err(|f| match f {
            // Outlook.com takes the login and then says no to all else, both
            // when IMAP is off and when it has troubles of its own
            Fail::No(s) if self.login.provider == Provider::Microsoft && s.to_lowercase().contains("not connected") => {
                Fail::Net(format!("{} ({s})", turned_off()))
            }
            f => f,
        })?;
        self.store.set_folders(self.account, &folders)?;
        self.say(Event::Changed);
        let mut round: Option<Instant> = None;
        let mut inbox = true;
        // Those that could not be had: not asked for again and again
        let mut skip: HashSet<i64> = HashSet::new();
        loop {
            // What the user waits for goes first
            while let Some(cmd) = self.held.take().or_else(|| self.commands.try_recv().ok()) {
                inbox |= cmd == Command::Sync;
                if cmd == Command::Sync {
                    round = None;
                }
                self.command(&mut c, cmd).await?;
            }
            if self.work(&mut c).await? {
                continue;
            }
            if let Some(id) = self.rest.pop() {
                self.command(&mut c, Command::Whole(id)).await?;
                continue;
            }
            if inbox {
                inbox = false;
                self.say(Event::State(self.account, State::Busy));
                self.sync_role(&mut c, Role::Inbox).await?;
                self.known = true;
                continue;
            }
            // After the inbox: on a bad line it may take long, or come to nothing
            if self.draft(&mut c).await? {
                continue;
            }
            if round.is_none_or(|t| t.elapsed() > AROUND) {
                round = Some(Instant::now());
                self.say(Event::State(self.account, State::Busy));
                // What is sent tells whom the user knows
                for r in [Role::Sent, Role::Archive, Role::Trash, Role::Junk, Role::Drafts] {
                    self.sync_role(&mut c, r).await?;
                    if !self.commands.is_empty() {
                        break;
                    }
                }
                if self.commands.is_empty() {
                    self.own_folders(&mut c).await?;
                }
                continue;
            }
            if self.some_bodies(&mut c, &mut skip).await? {
                continue;
            }
            self.say(Event::State(self.account, State::Online));
            if let Some(f) = self.store.folder_of(self.account, Role::Inbox)?
                && let Some((name, _)) = self.store.folder(f)?
                && c.selected().is_none_or(|s| s.name != name)
            {
                // Something may have come while the others were looked at
                self.sync_role(&mut c, Role::Inbox).await?;
            }
            if c.has_news() {
                inbox = true;
                continue;
            }
            let next = [self.store.next_op(self.account)?, self.store.next_draft(self.account)?]
                .into_iter()
                .flatten()
                .min()
                .map_or(AROUND, |t| Duration::from_secs(u64::try_from(t - when::now()).unwrap_or(0).max(1)));
            let woken = c.wait(next.min(AROUND), self.commands.recv()).await.map_err(|(f, cmd)| {
                self.held = cmd.flatten();
                f
            })?;
            match woken {
                Wake::Mail => inbox = true,
                Wake::Time => {}
                Wake::Asked(None) => {
                    c.close().await;
                    return Ok(());
                }
                Wake::Asked(Some(cmd)) => {
                    if cmd == Command::Sync {
                        inbox = true;
                        round = None;
                    }
                    self.command(&mut c, cmd).await?;
                }
            }
        }
    }

    async fn command(&mut self, c: &mut Conn, cmd: Command) -> Result<(), Fail> {
        match cmd {
            // Seen to in the loop
            Command::Sync | Command::Work => Ok(()),
            Command::Body(id) => match self.body(c, id).await {
                Ok(()) => {
                    self.say(Event::Body(id));
                    Ok(())
                }
                Err(f) => {
                    self.say(Event::NoBody(id, f.words().into()));
                    lost(f)
                }
            },
            Command::Folder(id) => self.sync(c, id).await.or_else(lost),
            Command::NewFolder(title) => match self.new_folder(c, &title).await {
                Ok(()) => Ok(()),
                Err(f) => {
                    self.say(Event::Refused(f.words().into()));
                    lost(f)
                }
            },
            Command::Older(id) => self.older(c, id).await.or_else(lost),
            Command::Whole(id) => {
                // Or nothing is known of it yet
                let mut r = if self.store.floor(id)? == 0 { self.sync(c, id).await } else { Ok(()) };
                for _ in 0..100 {
                    if r.is_err() {
                        break;
                    }
                    // What the user does meanwhile goes first
                    if !self.commands.is_empty() {
                        self.rest.push(id);
                        return Ok(());
                    }
                    if self.store.floor(id)? <= 1 {
                        break;
                    }
                    r = self.older(c, id).await;
                }
                self.say(Event::Whole(id));
                r.or_else(lost)
            }
            Command::Search(q) => {
                let r = self.search(c, &q).await;
                self.say(Event::Searched(self.account, r.as_ref().map(|n| *n).map_err(|f| f.words().to_string())));
                r.map(|_| ()).or_else(lost)
            }
        }
    }

    async fn new_folder(&mut self, c: &mut Conn, title: &str) -> Result<(), Fail> {
        c.make_folder(title).await?;
        let folders = c.folders(self.login.provider).await?;
        self.store.set_folders(self.account, &folders)?;
        self.say(Event::Changed);
        Ok(())
    }

    /// The user's own folders, where rules on the server may put things. Only
    /// those where something has happened are looked through.
    async fn own_folders(&mut self, c: &mut Conn) -> Result<(), Fail> {
        let all = self.store.folders()?.into_iter().filter(|f| f.account == self.account && f.role == Role::Other);
        for f in all.take(FOLDERS).collect::<Vec<_>>() {
            // Gmail's labels show what is among all the mail already
            if self.login.provider == Provider::Google && self.store.floor(f.id)? == 0 {
                continue;
            }
            let now = match c.status(&f.name).await {
                Ok(s) => s,
                Err(e) => {
                    lost(e)?;
                    continue;
                }
            };
            if self.folders.get(&f.id) != Some(&now) {
                // Only when all went well: otherwise it is looked at again
                match self.sync(c, f.id).await {
                    Ok(()) => drop(self.folders.insert(f.id, now)),
                    Err(e) => lost(e)?,
                }
            }
            if !self.commands.is_empty() {
                break;
            }
        }
        Ok(())
    }

    async fn sync_role(&mut self, c: &mut Conn, r: Role) -> Result<(), Fail> {
        match self.store.folder_of(self.account, r)? {
            // Without the inbox there is nothing to wait for: from the start
            Some(f) if r == Role::Inbox => self.sync(c, f).await.map_err(|e| match e {
                Fail::No(s) => Fail::Net(s),
                e => e,
            }),
            Some(f) => self.sync(c, f).await.or_else(lost),
            None => Ok(()),
        }
    }

    /// Makes a folder here the same as the one there.
    async fn sync(&mut self, c: &mut Conn, folder: i64) -> Result<(), Fail> {
        let Some((name, role)) = self.store.folder(folder)? else { return Ok(()) };
        let (exists, validity) = c.select(&name).await?;
        c.looks();
        self.store.validity(folder, validity)?;
        let whole = self.look_through(c, folder, role, exists).await?;
        if role == Role::Drafts && whole && self.store.drafts_seen(folder)? > 0 {
            self.say(Event::Changed);
        }
        if role == Role::Drafts {
            // All of them, as one that is not known of may have been sent
            self.whole(c, folder, 20).await?;
        }
        // What was moved here should have been among those
        for (id, message_id) in self.store.unsettled(folder)? {
            let uid = c.find(&message_id).await?;
            self.store.settle(id, uid)?;
            self.say(Event::Changed);
        }
        Ok(())
    }

    /// Gmail has what is being written among all the mail too.
    fn has_drafts_too(&self, role: Role) -> bool {
        role == Role::Archive && self.login.provider == Provider::Google
    }

    /// True if all that is there is known now.
    async fn look_through(&mut self, c: &mut Conn, folder: i64, role: Role, exists: u32) -> Result<bool, Fail> {
        let not_drafts = self.has_drafts_too(role);
        let known: HashMap<u32, _> = self.store.uids(folder)?.into_iter().collect();
        if exists == 0 {
            if !known.is_empty() {
                self.store.gone(folder, &known.keys().copied().collect::<Vec<_>>())?;
                self.say(Event::Changed);
            }
            if self.store.floor(folder)? == 0 {
                // All of it is known, and the first that comes is new
                self.store.set_floor(folder, 1)?;
            }
            return Ok(true);
        }
        let floor = self.store.floor(folder)?;
        if floor == 0 {
            let first = exists.saturating_sub(PAGE - 1).max(1);
            // The newest first, so that there soon is something to see
            let mut to = exists;
            let mut lowest = u32::MAX;
            while to >= first {
                let from = to.saturating_sub(74).max(first);
                let mut got = c.heads(&format!("{from}:{to}"), false).await?;
                lowest = got.iter().map(|a| a.uid).min().unwrap_or(lowest).min(lowest);
                got.retain(|a| !(not_drafts && a.draft));
                self.store.arrived(folder, &got)?;
                self.say(Event::Changed);
                if from == 1 {
                    break;
                }
                to = from - 1;
            }
            if lowest == u32::MAX {
                // They went away meanwhile, or the server is confused
                return Ok(false);
            }
            self.store.set_floor(folder, if first == 1 { 1 } else { lowest })?;
            return Ok(first == 1);
        }
        let mut now = c.marks(&format!("{floor}:*")).await?;
        if now.is_empty() {
            // There are some, but the server shows none: it is not to be
            // taken to mean that all are gone
            return Ok(false);
        }
        // "n:*" always gives the last one, though it be below
        now.retain(|(uid, ..)| *uid >= floor);
        let below: Vec<u32> = known.keys().copied().filter(|u| *u < floor).collect();
        for some in below.chunks(500) {
            now.extend(c.marks(&imap::set(some)).await?);
        }
        now.retain(|(.., draft)| !(not_drafts && *draft));
        let there: HashSet<u32> = now.iter().map(|(u, ..)| *u).collect();
        let gone: Vec<u32> = known.keys().copied().filter(|u| !there.contains(u)).collect();
        let mut changed = !gone.is_empty();
        self.store.gone(folder, &gone)?;
        let marks: Vec<_> = now.iter().filter(|(u, f, _)| known.get(u).is_some_and(|k| k != f)).map(|(u, f, _)| (*u, *f)).collect();
        changed |= self.store.flags_now(folder, &marks)? > 0;
        // Read after the marks: one may have been moved meanwhile
        let leaving = self.store.leaving(folder)?;
        let mut new: Vec<u32> = now.iter().map(|(u, ..)| *u).filter(|u| !known.contains_key(u) && !leaving.contains(u)).collect();
        new.sort_unstable_by(|a, b| b.cmp(a));
        for some in new.chunks(75) {
            let ids = self.store.arrived(folder, &c.heads(&imap::set(some), true).await?)?;
            self.say(Event::Changed);
            changed = false;
            if role == Role::Inbox && self.known && !ids.is_empty() {
                self.tell_of(c, &ids).await?;
            }
        }
        if changed {
            self.say(Event::Changed);
        }
        Ok(floor == 1)
    }

    /// Those that are few are fetched at once, so that what they say, and a
    /// code in them, can be told of too.
    async fn tell_of(&self, c: &mut Conn, ids: &[i64]) -> Result<(), Fail> {
        let (mut v, mut some) = (vec![], vec![]);
        for id in ids {
            if let Some(m) = self.store.message(*id)?
                && !m.flags.seen
                && self.store.place_of(*id)?.0 != Category::News
                && !m.head.from.is(&self.login.email)
            {
                v.push(*id);
                some.extend(m.uid.filter(|_| m.size < SMALL).map(|u| (*id, u)));
            }
        }
        if v.is_empty() {
            return Ok(());
        }
        let got = if v.len() <= 3 { self.fetch(c, &some).await } else { Ok(HashSet::new()) };
        let any = got.as_ref().is_ok_and(|g| !g.is_empty());
        self.say(Event::New(v));
        if any {
            self.say(Event::Changed);
        }
        got.map(|_| ())
    }

    /// `most`: so many times more is asked for.
    async fn whole(&mut self, c: &mut Conn, folder: i64, most: usize) -> Result<(), Fail> {
        for _ in 0..most {
            if self.store.floor(folder)? <= 1 {
                break;
            }
            self.older(c, folder).await?;
        }
        Ok(())
    }

    async fn older(&mut self, c: &mut Conn, folder: i64) -> Result<(), Fail> {
        let Some((name, role)) = self.store.folder(folder)? else { return Ok(()) };
        let not_drafts = self.has_drafts_too(role);
        let floor = self.store.floor(folder)?;
        if floor <= 1 {
            return Ok(());
        }
        let (_, validity) = c.select(&name).await?;
        if self.store.validity(folder, validity)? {
            return Ok(());
        }
        let all = c.search(&[format!("UID 1:{}", floor - 1)]).await?;
        let some = &all[..all.len().min(PAGE as usize)];
        for part in some.chunks(75) {
            let mut got = c.heads(&imap::set(part), true).await?;
            got.retain(|a| !(not_drafts && a.draft));
            self.store.arrived(folder, &got)?;
            self.say(Event::Changed);
        }
        self.store.set_floor(folder, if some.len() == all.len() { 1 } else { *some.last().unwrap_or(&1) })?;
        self.say(Event::Changed);
        Ok(())
    }

    async fn search(&mut self, c: &mut Conn, q: &Query) -> Result<usize, Fail> {
        let mut what = q.imap();
        let mut folders: Vec<i64> = vec![];
        // Gmail has everything in one place
        let roles: &[Role] =
            if self.login.provider == Provider::Google { &[Role::Archive] } else { &[Role::Inbox, Role::Archive, Role::Sent] };
        for r in q.place.as_ref().map_or(roles, std::slice::from_ref).iter().filter(|r| !q.outside.contains(r)) {
            folders.extend(self.store.folder_of(self.account, *r)?);
        }
        if self.login.provider != Provider::Google && q.place.is_none() {
            folders.extend(
                self.store.folders()?.into_iter().filter(|f| f.account == self.account && f.role == Role::Other).map(|f| f.id).take(15),
            );
        }
        let mut found = 0;
        for f in folders {
            let Some((name, role)) = self.store.folder(f)? else { continue };
            let (exists, validity) = c.select(&name).await?;
            // One that has never been looked at has no floor to stand on yet
            if exists == 0 || self.store.validity(f, validity)? {
                continue;
            }
            if self.store.floor(f)? == 0 {
                self.sync(c, f).await?;
            }
            let known: HashSet<u32> = self.store.uids(f)?.into_iter().map(|(u, _)| u).collect();
            let hits = match c.search(&what).await {
                // Outlook looks for no other letters than those of ASCII
                Err(Fail::No(_)) if what.len() > 1 => {
                    let plain = q.plain().ok_or_else(|| {
                        Fail::No(
                            tr(
                                "Servern kan inte söka på ord med å, ä och ö. Prova ett längre ord.",
                                "The server cannot search for such letters. Try a longer word.",
                            )
                            .into(),
                        )
                    })?;
                    what = plain.imap();
                    c.search(&what).await?
                }
                r => r?,
            };
            let hits: Vec<u32> = hits.into_iter().take(80).filter(|u| !known.contains(u)).collect();
            if !hits.is_empty() {
                let mut got = c.heads(&imap::set(&hits), true).await?;
                got.retain(|a| !(a.draft && self.has_drafts_too(role)));
                self.store.arrived(f, &got)?;
                found += got.len();
                // The words, so that they are found here too
                let (mut some, mut size) = (vec![], 0);
                for (id, folder, uid, s) in self.store.wordless(self.account, LARGE, 400)? {
                    if folder == f && hits.contains(&uid) && size < 4_000_000 {
                        some.push((id, uid));
                        size += s;
                    }
                }
                self.fetch(c, &some).await?;
            }
        }
        Ok(found)
    }

    /// A number of messages in the selected folder.
    async fn fetch(&self, c: &mut Conn, some: &[(i64, u32)]) -> Result<HashSet<i64>, Fail> {
        let mut got = HashSet::new();
        if some.is_empty() {
            return Ok(got);
        }
        let uids: Vec<u32> = some.iter().map(|(_, u)| *u).collect();
        for (uid, raw) in c.bodies(&uids).await? {
            if let Some((id, _)) = some.iter().find(|(_, u)| *u == uid) {
                let (store, id) = (self.store.clone(), *id);
                // Making sense of it takes some time
                tokio::task::spawn_blocking(move || store.set_body(id, &raw)).await.map_err(|e| Fail::Here(e.to_string()))??;
                got.insert(id);
            }
        }
        Ok(got)
    }

    /// The next few that have no words yet. False when there are none.
    async fn some_bodies(&mut self, c: &mut Conn, skip: &mut HashSet<i64>) -> Result<bool, Fail> {
        let mut v = self.store.wordless(self.account, LARGE, 40 + skip.len())?;
        v.retain(|(id, ..)| !skip.contains(id));
        let Some((_, folder, ..)) = v.first().copied() else { return Ok(false) };
        let (mut some, mut size) = (vec![], 0);
        for (id, f, uid, s) in v {
            if f == folder && some.len() < 20 && size < 2_000_000 {
                some.push((id, uid));
                size += s;
            }
        }
        let Some((name, _)) = self.store.folder(folder)? else { return Ok(false) };
        if c.selected().is_none_or(|s| s.name != name) {
            let (_, validity) = c.select(&name).await?;
            if self.store.validity(folder, validity)? {
                return Ok(true);
            }
        }
        let got = match self.fetch(c, &some).await {
            Err(Fail::No(_)) => HashSet::new(),
            r => r?,
        };
        skip.extend(some.iter().map(|(id, _)| *id).filter(|id| !got.contains(id)));
        self.say(Event::Changed);
        Ok(true)
    }

    /// One that the user has opened.
    async fn body(&mut self, c: &mut Conn, id: i64) -> Result<(), Fail> {
        let gone = || Fail::No(tr("Mejlet finns inte kvar på servern.", "The message is no longer on the server.").into());
        let m = self.store.message(id)?.ok_or_else(gone)?;
        if self.store.body(id)?.is_some() {
            return Ok(());
        }
        if m.size > HUGE {
            return Err(Fail::No(tr("Mejlet är för stort.", "The message is too large.").into()));
        }
        let (name, _) = self.store.folder(m.folder)?.ok_or_else(gone)?;
        let (_, validity) = c.select(&name).await?;
        if self.store.validity(m.folder, validity)? {
            return Err(gone());
        }
        let uid = match m.uid {
            Some(u) => Some(u),
            None => c.find(&m.head.message_id).await?,
        };
        let got = self.fetch(c, &[(id, uid.ok_or_else(gone)?)]).await?;
        if got.is_empty() { Err(gone()) } else { Ok(()) }
    }

    /// What the user has done, done there too. True if anything was.
    async fn work(&mut self, c: &mut Conn) -> Result<bool, Fail> {
        let v = self.store.waiting(self.account, when::now())?;
        let any = !v.is_empty();
        let mut look: HashSet<i64> = HashSet::new();
        let mut rest = &v[..];
        while !rest.is_empty() {
            let (what, n) = self.alike(rest)?;
            let (now, later) = rest.split_at(n);
            rest = later;
            let now = self.store.begin(now)?;
            if let Some(what) = what.filter(|_| now.len() > 1)
                && let Some(to) = self.together(c, &what, &now).await?
            {
                self.store.all_done(&now)?;
                look.extend(to);
                continue;
            }
            self.each(c, &now, &mut look).await?;
        }
        // They have new numbers where they have come
        for f in look {
            self.sync(c, f).await.or_else(lost)?;
        }
        Ok(any)
    }

    /// How many of the first are the same thing done with different messages
    /// in the same folder, and what that is. One is always one.
    fn alike(&self, v: &[Waiting]) -> Result<(Option<Alike>, usize), Fail> {
        let mut first: Option<Alike> = None;
        for (n, w) in v.iter().take(TOGETHER).enumerate() {
            let this = match &w.op {
                Op::Flag { message, star, on } => self.store.message(*message)?.and_then(|m| {
                    let does = Does::Flag(*star, *on);
                    Some(Alike { folder: m.folder, validity: 0, does, uids: vec![m.uid?] })
                }),
                Op::Move { from, uid: Some(u), validity, to, .. } => {
                    Some(Alike { folder: *from, validity: *validity, does: Does::Move(*to), uids: vec![*u] })
                }
                Op::Delete { from, uid: Some(u), validity, own: false, .. } => {
                    Some(Alike { folder: *from, validity: *validity, does: Does::Delete, uids: vec![*u] })
                }
                _ => None,
            };
            match (&mut first, this) {
                (None, None) => return Ok((None, 1)),
                (None, t) => first = t,
                (Some(f), Some(t)) if (f.folder, f.validity, f.does) == (t.folder, t.validity, t.does) => f.uids.extend(t.uids),
                _ => return Ok((first, n)),
            }
        }
        Ok((first, v.len().min(TOGETHER)))
    }

    /// Many at once, which is a great deal faster. None if it has to be done
    /// one by one: then the server says which of them it is that it will not.
    async fn together(&mut self, c: &mut Conn, a: &Alike, now: &[Waiting]) -> Result<Option<Vec<i64>>, Fail> {
        let Some((name, _)) = self.store.folder(a.folder)? else { return Ok(None) };
        let validity = match c.selected().filter(|s| s.name == name) {
            Some(s) => s.validity,
            None => match c.select(&name).await {
                Ok((_, v)) => v,
                Err(Fail::No(_)) => return Ok(None),
                Err(f) => return Err(f),
            },
        };
        if self.store.validity(a.folder, validity)? || (a.validity != 0 && a.validity != validity) {
            return Ok(None);
        }
        // Some may have been taken back since they were counted
        let uids = match self.alike(now)? {
            (Some(b), n) if n == now.len() => b.uids,
            _ => return Ok(None),
        };
        let all = imap::set(&uids);
        let (r, to) = match a.does {
            Does::Flag(star, on) => (c.mark(&all, star, on).await, None),
            Does::Move(to) => {
                let Some((there, _)) = self.store.folder(to)? else { return Ok(None) };
                (c.move_to(&all, &there).await, Some(to))
            }
            Does::Delete => (c.delete(&all).await, None),
        };
        match r {
            Ok(()) => Ok(Some(to.into_iter().collect())),
            Err(Fail::No(_)) => Ok(None),
            Err(f) => Err(f),
        }
    }

    async fn each(&mut self, c: &mut Conn, v: &[Waiting], look: &mut HashSet<i64>) -> Result<(), Fail> {
        for w in v {
            match self.one(c, w).await {
                Ok(to) => {
                    self.store.done(w.id)?;
                    look.extend(to);
                }
                Err(Fail::No(s)) => {
                    if self.store.failed(w)? {
                        self.say(Event::Refused(format!(
                            "{} ({s})",
                            tr(
                                "Servern ville inte göra ändringen, så den är ångrad.",
                                "The server would not make the change, so it is undone."
                            )
                        )));
                        self.say(Event::Changed);
                    }
                }
                Err(f) => return Err(f),
            }
        }
        Ok(())
    }

    /// Puts a draft that has been changed here among those on the server, so
    /// that it can be gone on with on the phone. True if there was one.
    async fn draft(&mut self, c: &mut Conn) -> Result<bool, Fail> {
        let Some((id, d)) = self.store.draft_due(self.account, when::now())? else { return Ok(false) };
        let there = self.store.folder_of(self.account, Role::Drafts)?.filter(|_| !self.no_drafts);
        let r = match there {
            Some(f) => self.put_draft(c, f, id, &d).await,
            None => Ok(false),
        };
        match r {
            Ok(true) => {}
            // Not before it has been changed
            Ok(false) => self.store.draft_waits(id, &d, None)?,
            Err(Fail::No(s) | Fail::Here(s)) => {
                eprintln!("kuvert: {s}");
                self.store.draft_waits(id, &d, Some(when::now() + 3600))?;
            }
            Err(f) => return Err(f),
        }
        self.say(Event::Kept(id));
        Ok(true)
    }

    async fn put_draft(&mut self, c: &mut Conn, folder: i64, id: i64, d: &compose::Draft) -> Result<bool, Fail> {
        let Some((name, _)) = self.store.folder(folder)? else { return Ok(false) };
        let Some(from) = self.store.accounts()?.into_iter().find(|a| a.id == self.account).map(|a| a.address_of(&d.from)) else {
            return Ok(false);
        };
        let draft = d.clone();
        let built = tokio::task::spawn_blocking(move || draft.unfinished(&from)).await.map_err(|e| Fail::Here(e.to_string()))??;
        let Some(b) = built else { return Ok(false) };
        if !self.store.draft_goes(id, &b.message_id)? {
            return Ok(true);
        }
        if c.put_draft(&name, &b.raw, &b.message_id).await?.is_none() {
            self.no_drafts = true;
            return Ok(false);
        }
        self.store.draft_went(id, self.account, d, &b.message_id)?;
        self.work(c).await?;
        self.sync(c, folder).await?;
        self.say(Event::Changed);
        Ok(true)
    }

    /// Takes away for good what Kuvert itself has put among the drafts.
    async fn take_away(&self, c: &mut Conn, uid: u32, message_id: &str) -> Result<(), Fail> {
        let trash = self.store.folder_of(self.account, Role::Trash)?.map(|f| self.store.folder(f)).transpose()?.flatten();
        let Some((trash, _)) = trash.filter(|_| self.login.provider == Provider::Google) else { return c.delete(&uid.to_string()).await };
        // At Gmail it would only lose its label, and be left among all the mail
        c.move_to(&uid.to_string(), &trash).await?;
        c.select(&trash).await?;
        match c.find(message_id).await? {
            Some(uid) => c.delete(&uid.to_string()).await,
            None => Ok(()),
        }
    }

    /// The folders to look through after it.
    async fn one(&mut self, c: &mut Conn, w: &Waiting) -> Result<Vec<i64>, Fail> {
        let (folder, uid, message_id, then) = match &w.op {
            Op::Flag { message, .. } => match self.store.message(*message)? {
                Some(m) => (m.folder, m.uid, m.head.message_id, 0),
                // It is gone, and so is what was to be done
                None => return Ok(vec![]),
            },
            Op::Move { from, uid, message_id, validity, .. } | Op::Delete { from, uid, message_id, validity, .. } => {
                (*from, *uid, message_id.clone(), *validity)
            }
        };
        let Some((name, _)) = self.store.folder(folder)? else { return Ok(vec![]) };
        let validity = match c.selected().filter(|s| s.name == name) {
            Some(s) => s.validity,
            None => c.select(&name).await?.1,
        };
        // A number from before the server began to count again is that of
        // another message now
        let anew = self.store.validity(folder, validity)? || (then != 0 && then != validity);
        let own = matches!(w.op, Op::Delete { own: true, .. });
        let uid = match uid.filter(|_| !anew) {
            Some(u) => u,
            None => match c.find(&message_id).await? {
                Some(u) => u,
                None if own => return Ok(vec![]),
                None => return Err(Fail::No(tr("mejlet finns inte där längre", "the message is no longer there").into())),
            },
        };
        // One that went on before its number was known may have been listed
        // where it was for a moment
        let mut look = match &w.op {
            Op::Move { uid: None, from, .. } | Op::Delete { uid: None, from, .. } => vec![*from],
            _ => vec![],
        };
        match &w.op {
            Op::Flag { star, on, .. } => c.mark(&uid.to_string(), *star, *on).await?,
            Op::Move { to, .. } => {
                let Some((there, _)) = self.store.folder(*to)? else { return Ok(vec![]) };
                c.move_to(&uid.to_string(), &there).await?;
                look.push(*to);
            }
            Op::Delete { .. } if own => self.take_away(c, uid, &message_id).await?,
            Op::Delete { .. } => c.delete(&uid.to_string()).await?,
        }
        Ok(look)
    }
}

fn turned_off() -> &'static str {
    tr(
        "Outlook släpper inte in e-postprogram. Slå på det på outlook.com: Inställningar > E-post > Vidarebefordran och IMAP > ”Låt enheter och appar använda IMAP”.",
        "Outlook does not let mail programs in. Turn it on at outlook.com: Settings > Mail > Forwarding and IMAP > “Let devices and apps use IMAP”.",
    )
}

/// A no is not the end of the connection.
fn lost(f: Fail) -> Result<(), Fail> {
    if let Fail::No(s) = f {
        eprintln!("kuvert: {s}");
        return Ok(());
    }
    Err(f)
}

// ── Sending ─────────────────────────────────────────────────────────────

struct Sender {
    account: i64,
    login: Arc<Login>,
    store: Store,
    events: UnboundedSender<Event>,
    post: Arc<Notify>,
    reader: UnboundedSender<Command>,
}

/// After this many times the user is told.
const TOLD: u32 = 5;

enum NotSent {
    /// It has not gone, and is tried again.
    Later(String),
    /// The user has to do something, or to look.
    Stop(String),
    /// The account has no SMTP.
    NoSmtp,
}

impl Sender {
    async fn run(self) {
        loop {
            let next = match self.store.take_outgoing(self.account, when::now()) {
                Ok(Some(o)) => {
                    self.one(o).await;
                    continue;
                }
                Ok(None) => self.store.next_post(self.account).ok().flatten(),
                Err(e) => {
                    let _ = self.events.send(Event::Refused(e));
                    None
                }
            };
            let wait = next.map_or(60, |t| u64::try_from(t - when::now()).unwrap_or(0).clamp(1, 60));
            tokio::select! {
                () = self.post.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(wait)) => {}
            }
        }
    }

    async fn one(&self, o: Outgoing) {
        let r = match self.deliver(&o).await {
            Ok(id) => {
                let r = self.store.sent(&o, id);
                let _ = self.events.send(Event::Sent(o.id));
                let _ = self.reader.send(Command::Sync);
                r
            }
            Err(NotSent::Later(s)) => self.store.not_sent(o.id, None).map(|n| {
                if n == TOLD {
                    let to = o.built.recipients.first().cloned().unwrap_or_default();
                    let words = tr(
                        "Mejlet har inte gått iväg än. Kuvert fortsätter att försöka.",
                        "The message has not gone yet. Kuvert keeps trying.",
                    );
                    let _ = self.events.send(Event::Refused(format!("{to}: {words} ({s})")));
                }
            }),
            Err(NotSent::Stop(s)) => {
                let r = self.store.not_sent(o.id, Some(&s)).map(|_| ());
                let _ = self.events.send(Event::NotSent(o.id, s));
                r
            }
            Err(NotSent::NoSmtp) => {
                let r = self.store.not_sent(o.id, Some(store::NO_SMTP)).map(|_| ());
                let _ = self.events.send(Event::NoSmtp(self.account));
                let _ = self.events.send(Event::NotSent(o.id, store::no_smtp().into()));
                r
            }
        };
        if let Err(e) = r {
            let _ = self.events.send(Event::Refused(e));
        }
        let _ = self.events.send(Event::Changed);
    }

    async fn deliver(&self, o: &Outgoing) -> Result<Given, NotSent> {
        let envelope = compose::envelope(&self.login.email, &o.built.recipients).map_err(NotSent::Stop)?;
        let token = self.token(None).await?;
        // Up to here nothing has been sent, and it can safely be tried again
        let smtp = match self.smtp(&token).await {
            Err(NotSent::Stop(_)) => self.smtp(&self.token(Some(&token)).await?).await,
            r => r,
        };
        if matches!(smtp, Err(NotSent::NoSmtp)) {
            return self.other_way(o).await.map(|()| Given::Unknown);
        }
        let mut smtp = smtp?;
        // Nothing in there gives up by itself. From 20 kB a second.
        let long = Duration::from_secs(180 + o.built.raw.len() as u64 / 20_000);
        let Ok(r) = tokio::time::timeout(long, smtp.send(&envelope, &o.built.raw)).await else {
            return Err(NotSent::Stop(look_in_sent()));
        };
        // It has gone, or not. What comes after does not change that.
        tokio::spawn(async move { tokio::time::timeout(Duration::from_secs(5), smtp.abort()).await });
        match r {
            Ok(r) => Ok(r.message().find_map(|l| given_id(self.login.provider, l)).map_or(Given::Same, Given::New)),
            Err(e) if e.is_permanent() || e.is_client() => Err(NotSent::Stop(explain(&e))),
            Err(e) if e.is_transient() => Err(NotSent::Later(explain(&e))),
            // Lost on the way: it may have come all the same
            Err(_) => Err(NotSent::Stop(look_in_sent())),
        }
    }

    async fn other_way(&self, o: &Outgoing) -> Result<(), NotSent> {
        let other = self.login.provider.endpoints().other.ok_or(NotSent::NoSmtp)?;
        if let Some(why) = graph::refusal(&o.built) {
            return Err(NotSent::Stop(why));
        }
        let token = self.login.other(other.scope).await.map_err(|f| NotSent::Later(f.words().into()))?.ok_or(NotSent::NoSmtp)?;
        graph::send(&other.url, &token, &o.built).await.map_err(|f| match f {
            graph::Failed::Later(s) => NotSent::Later(s),
            graph::Failed::Login => NotSent::NoSmtp,
            graph::Failed::Stop(s) => {
                NotSent::Stop(format!("{} ({s})", tr("Servern tog inte emot mejlet", "The server did not accept the message")))
            }
            graph::Failed::Lost => NotSent::Stop(look_in_sent()),
        })
    }

    async fn token(&self, not: Option<&Secret>) -> Result<Secret, NotSent> {
        self.login.token(not).await.map_err(|f| match f {
            Fail::Net(s) => NotSent::Later(s),
            f => NotSent::Stop(f.words().into()),
        })
    }

    async fn smtp(&self, token: &Secret) -> Result<AsyncSmtpConnection, NotSent> {
        tokio::time::timeout(SMTP_PATIENCE, self.smtp_in(token))
            .await
            .unwrap_or_else(|_| Err(NotSent::Later(tr("Servern svarar inte", "The server does not answer").into())))
    }

    /// Connected and logged in, or `Stop` when the server does not want it.
    async fn smtp_in(&self, token: &Secret) -> Result<AsyncSmtpConnection, NotSent> {
        let s = self.login.provider.endpoints().smtp;
        let why = |e: SmtpError| if e.is_permanent() || e.is_client() { NotSent::Stop(explain(&e)) } else { NotSent::Later(explain(&e)) };
        // An address without a name: what the computer is called is its own
        let me = ClientId::Ipv4(std::net::Ipv4Addr::LOCALHOST);
        let tls = TlsParameters::new(s.host.clone()).map_err(why)?;
        let at_once = (s.security == Security::Tls).then(|| tls.clone());
        let mut c = AsyncSmtpConnection::connect_tokio1((s.host.as_str(), s.port), Some(Duration::from_secs(90)), &me, at_once, None)
            .await
            .map_err(why)?;
        if s.security == Security::StartTls {
            // Goes no further if the server does not go over to TLS
            c.starttls(tls, &me).await.map_err(why)?;
        }
        if !c.is_encrypted() && matches!(s.security, Security::Tls | Security::StartTls) {
            return Err(NotSent::Stop("TLS".into()));
        }
        let me = Credentials::new(self.login.email.clone(), token.to_string());
        c.auth(&[Mechanism::Xoauth2], &me).await.map_err(|e| {
            let closed = self.login.provider == Provider::Microsoft && graph::is_needed(&e.to_string());
            if closed { NotSent::NoSmtp } else { why(e) }
        })?;
        Ok(c)
    }
}

/// Outlook puts its own id on what is sent, and tells it in the answer:
/// "2.0.0 OK <ABC@DEF.eurprd01.prod.outlook.com> [Hostname=…]".
fn given_id(p: Provider, line: &str) -> Option<String> {
    let id = line.split_once('<')?.1.split_once('>')?.0;
    let whole = id.contains('@') && id.len() < 300 && !id.contains(|c: char| c.is_whitespace() || c.is_control());
    (p == Provider::Microsoft && whole).then(|| id.to_string())
}

fn look_in_sent() -> String {
    tr(
        "Förbindelsen bröts medan mejlet skickades. Titta i Skickat innan du försöker igen.",
        "The connection was lost while this was being sent. Look in Sent before you try again.",
    )
    .into()
}

fn explain(e: &SmtpError) -> String {
    let why: String = crate::address::clean(&e.to_string()).chars().take(300).collect();
    format!("{} ({why})", tr("Servern tog inte emot mejlet", "The server did not accept the message"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_that_outlook_gives() {
        let line = "2.0.0 OK <AM0PR01@EURP189.PROD.OUTLOOK.COM> [Hostname=AM0PR01.eurprd01.prod.outlook.com]";
        assert_eq!(given_id(Provider::Microsoft, line).as_deref(), Some("AM0PR01@EURP189.PROD.OUTLOOK.COM"));
        for (p, l) in [(Provider::Google, line), (Provider::Microsoft, "2.0.0 OK 1734 a1-2 - gsmtp"), (Provider::Microsoft, "OK <a b@c>")] {
            assert_eq!(given_id(p, l), None);
        }
    }
}
