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
use crate::store::{Account, Op, Outgoing, Role, Store, Waiting};
use crate::{compose, tr, when};

/// How many are fetched the first time, and when older ones are asked for.
const PAGE: u32 = 300;
/// Those that are larger wait until they are opened.
const LARGE: u64 = 400_000;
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
    NotSent(i64, String),
    /// The server has looked; how many it found that were not here.
    Searched(i64, Result<usize, String>),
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
    Search(Query),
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
        self.begin(account, client, Some(l.tokens));
        Ok(id)
    }

    pub fn start(&mut self, account: Account, client: Client) {
        self.begin(account, client, None);
    }

    fn begin(&mut self, account: Account, client: Client, tokens: Option<Tokens>) {
        self.stop(account.id);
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
        if let Some(refresh) = self.secrets.get(&name).await? {
            oauth::revoke(account.provider, &refresh).await;
        }
        self.secrets.remove(&name).await?;
        self.store.remove_account(account.id)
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
            let Err(f) = self.connected().await else { return };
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
                        Some(Command::Body(id)) => self.say(Event::NoBody(id, f.words().into())),
                        Some(Command::Search(_)) => self.say(Event::Searched(self.account, Err(f.words().into()))),
                        Some(_) => {}
                    }
                }
            }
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
                    (Fail::Login(s), Provider::Microsoft) => Fail::Login(format!(
                        "{} ({s})",
                        tr(
                            "Outlook släpper inte in e-postprogram. Slå på det på outlook.com: Inställningar > E-post > Vidarebefordran och IMAP > ”Låt enheter och appar använda IMAP”.",
                            "Outlook does not let mail programs in. Turn it on at outlook.com: Settings > Mail > Forwarding and IMAP > “Let devices and apps use IMAP”.",
                        )
                    )),
                    (Fail::Login(s), Provider::Google) => {
                        Fail::Login(format!("{} ({s})", tr("Gmail godtog inte inloggningen. Logga in igen.", "Gmail did not accept the login. Log in again.")))
                    }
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
        let folders = c.folders().await?;
        self.store.set_folders(self.account, &folders)?;
        self.say(Event::Changed);
        let mut round: Option<Instant> = None;
        let mut inbox = true;
        // Those that could not be had: not asked for again and again
        let mut skip: HashSet<i64> = HashSet::new();
        loop {
            // What the user waits for goes first
            while let Ok(cmd) = self.commands.try_recv() {
                inbox |= cmd == Command::Sync;
                if cmd == Command::Sync {
                    round = None;
                }
                self.command(&mut c, cmd).await?;
            }
            if self.work(&mut c).await? {
                continue;
            }
            if inbox {
                inbox = false;
                self.say(Event::State(self.account, State::Busy));
                self.sync_role(&mut c, Role::Inbox).await?;
                self.known = true;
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
                continue;
            }
            if self.some_bodies(&mut c, &mut skip).await? {
                continue;
            }
            self.say(Event::State(self.account, State::Online));
            if let Some(f) = self.store.folder_of(self.account, Role::Inbox)?
                && let Some((name, _)) = self.store.folder(f)?
                && c.selected() != Some(&name)
            {
                // Something may have come while the others were looked at
                self.sync_role(&mut c, Role::Inbox).await?;
            }
            let next = self
                .store
                .next_op(self.account)?
                .map_or(AROUND, |t| Duration::from_secs(u64::try_from(t - when::now()).unwrap_or(0).max(1)));
            match c.wait(next.min(AROUND), self.commands.recv()).await? {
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
            Command::Folder(id) => self.sync(c, id).await,
            Command::Older(id) => self.older(c, id).await.or_else(lost),
            Command::Search(q) => {
                let r = self.search(c, &q).await;
                self.say(Event::Searched(self.account, r.as_ref().map(|n| *n).map_err(|f| f.words().to_string())));
                r.map(|_| ()).or_else(lost)
            }
        }
    }

    async fn sync_role(&mut self, c: &mut Conn, r: Role) -> Result<(), Fail> {
        match self.store.folder_of(self.account, r)? {
            Some(f) => self.sync(c, f).await.or_else(lost),
            None => Ok(()),
        }
    }

    /// Makes a folder here the same as the one there.
    async fn sync(&mut self, c: &mut Conn, folder: i64) -> Result<(), Fail> {
        let Some((name, role)) = self.store.folder(folder)? else { return Ok(()) };
        let (exists, validity) = c.select(&name).await?;
        self.store.validity(folder, validity)?;
        let known: HashMap<u32, _> = self.store.uids(folder)?.into_iter().collect();
        if exists == 0 {
            if !known.is_empty() {
                self.store.gone(folder, &known.keys().copied().collect::<Vec<_>>())?;
                self.say(Event::Changed);
            }
            return Ok(());
        }
        let floor = self.store.floor(folder)?;
        if floor == 0 {
            let first = exists.saturating_sub(PAGE - 1).max(1);
            // The newest first, so that there soon is something to see
            let mut to = exists;
            let mut lowest = u32::MAX;
            while to >= first {
                let from = to.saturating_sub(74).max(first);
                let got = c.heads(&format!("{from}:{to}"), false).await?;
                lowest = got.iter().map(|a| a.uid).min().unwrap_or(lowest).min(lowest);
                self.store.arrived(folder, &got)?;
                self.say(Event::Changed);
                if from == 1 {
                    break;
                }
                to = from - 1;
            }
            self.store.set_floor(folder, if first == 1 { 1 } else { lowest })?;
            return Ok(());
        }
        let mut now = c.marks(&format!("{floor}:*")).await?;
        // "n:*" always gives the last one, though it be below
        now.retain(|(uid, _)| *uid >= floor);
        let below: Vec<u32> = known.keys().copied().filter(|u| *u < floor).collect();
        for some in below.chunks(500) {
            now.extend(c.marks(&imap::set(some)).await?);
        }
        let there: HashSet<u32> = now.iter().map(|(u, _)| *u).collect();
        let gone: Vec<u32> = known.keys().copied().filter(|u| !there.contains(u)).collect();
        let mut changed = !gone.is_empty();
        self.store.gone(folder, &gone)?;
        let marks: Vec<_> = now.iter().filter(|(u, f)| known.get(u).is_some_and(|k| k != f)).copied().collect();
        changed |= self.store.flags_now(folder, &marks)? > 0;
        let mut new: Vec<u32> = now.iter().map(|(u, _)| *u).filter(|u| !known.contains_key(u)).collect();
        new.sort_unstable_by(|a, b| b.cmp(a));
        for some in new.chunks(75) {
            let ids = self.store.arrived(folder, &c.heads(&imap::set(some), true).await?)?;
            self.say(Event::Changed);
            changed = false;
            if role == Role::Inbox && self.known && !ids.is_empty() {
                self.tell_of(&ids)?;
            }
        }
        if changed {
            self.say(Event::Changed);
        }
        Ok(())
    }

    fn tell_of(&self, ids: &[i64]) -> Result<(), Fail> {
        let mut v = vec![];
        for id in ids {
            if let Some(m) = self.store.message(*id)?
                && !m.flags.seen
                && m.head.category != Category::News
                && !m.head.from.is(&self.login.email)
            {
                v.push(*id);
            }
        }
        if !v.is_empty() {
            self.say(Event::New(v));
        }
        Ok(())
    }

    async fn older(&mut self, c: &mut Conn, folder: i64) -> Result<(), Fail> {
        let Some((name, _)) = self.store.folder(folder)? else { return Ok(()) };
        let floor = self.store.floor(folder)?;
        if floor <= 1 {
            return Ok(());
        }
        let (_, validity) = c.select(&name).await?;
        if self.store.validity(folder, validity)? {
            return Ok(());
        }
        let all = c.search(&format!("UID 1:{}", floor - 1)).await?;
        let some = &all[..all.len().min(PAGE as usize)];
        for part in some.chunks(75) {
            self.store.arrived(folder, &c.heads(&imap::set(part), true).await?)?;
            self.say(Event::Changed);
        }
        self.store.set_floor(folder, if some.len() == all.len() { 1 } else { *some.last().unwrap_or(&1) })?;
        self.say(Event::Changed);
        Ok(())
    }

    async fn search(&mut self, c: &mut Conn, q: &Query) -> Result<usize, Fail> {
        let what = q.imap();
        let mut folders: Vec<i64> = vec![];
        // Gmail has everything in one place
        let roles: &[Role] =
            if self.login.provider == Provider::Google { &[Role::Archive] } else { &[Role::Inbox, Role::Archive, Role::Sent] };
        for r in roles {
            folders.extend(self.store.folder_of(self.account, *r)?);
        }
        if self.login.provider != Provider::Google {
            folders.extend(
                self.store.folders()?.into_iter().filter(|f| f.account == self.account && f.role == Role::Other).map(|f| f.id).take(15),
            );
        }
        let mut found = 0;
        for f in folders {
            let Some((name, _)) = self.store.folder(f)? else { continue };
            let (exists, validity) = c.select(&name).await?;
            // One that has never been looked at has no floor to stand on yet
            if exists == 0 || self.store.validity(f, validity)? {
                continue;
            }
            if self.store.floor(f)? == 0 {
                self.sync(c, f).await?;
            }
            let known: HashSet<u32> = self.store.uids(f)?.into_iter().map(|(u, _)| u).collect();
            let hits: Vec<u32> = c.search(&what).await?.into_iter().take(80).filter(|u| !known.contains(u)).collect();
            if !hits.is_empty() {
                self.store.arrived(f, &c.heads(&imap::set(&hits), true).await?)?;
                found += hits.len();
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
        if c.selected() != Some(&name) {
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
        for w in v {
            match self.one(c, &w).await {
                Ok(to) => {
                    self.store.done(w.id)?;
                    look.extend(to);
                }
                Err(Fail::No(s)) => {
                    if self.store.failed(&w)? {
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
        // They have new numbers where they have come
        for f in look {
            self.sync(c, f).await.or_else(lost)?;
        }
        Ok(any)
    }

    async fn one(&mut self, c: &mut Conn, w: &Waiting) -> Result<Option<i64>, Fail> {
        let (folder, uid, message_id) = match &w.op {
            Op::Flag { message, .. } => match self.store.message(*message)? {
                Some(m) => (m.folder, m.uid, m.head.message_id),
                // It is gone, and so is what was to be done
                None => return Ok(None),
            },
            Op::Move { from, uid, message_id, .. } | Op::Delete { from, uid, message_id } => (*from, *uid, message_id.clone()),
        };
        let Some((name, _)) = self.store.folder(folder)? else { return Ok(None) };
        let (_, validity) = c.select(&name).await?;
        let anew = self.store.validity(folder, validity)?;
        let uid = match uid.filter(|_| !anew) {
            Some(u) => u,
            None => c
                .find(&message_id)
                .await?
                .ok_or_else(|| Fail::No(tr("mejlet finns inte där längre", "the message is no longer there").into()))?,
        };
        match &w.op {
            Op::Flag { star, on, .. } => c.mark(uid, *star, *on).await.map(|()| None),
            Op::Move { to, .. } => {
                let Some((there, _)) = self.store.folder(*to)? else { return Ok(None) };
                c.move_to(uid, &there).await.map(|()| Some(*to))
            }
            Op::Delete { .. } => c.delete(uid).await.map(|()| None),
        }
    }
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

enum NotSent {
    /// It has not gone, and is tried again.
    Later,
    /// The user has to do something, or to look.
    Stop(String),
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
            Ok(()) => {
                let r = self.store.sent(&o);
                let _ = self.events.send(Event::Sent(o.id));
                let _ = self.reader.send(Command::Sync);
                r
            }
            Err(NotSent::Later) => self.store.not_sent(o.id, None),
            Err(NotSent::Stop(s)) => {
                let r = self.store.not_sent(o.id, Some(&s));
                let _ = self.events.send(Event::NotSent(o.id, s));
                r
            }
        };
        if let Err(e) = r {
            let _ = self.events.send(Event::Refused(e));
        }
        let _ = self.events.send(Event::Changed);
    }

    async fn deliver(&self, o: &Outgoing) -> Result<(), NotSent> {
        let envelope = compose::envelope(&self.login.email, &o.built.recipients).map_err(NotSent::Stop)?;
        let token = self.token(None).await?;
        // Up to here nothing has been sent, and it can safely be tried again
        let mut smtp = match self.smtp(&token).await {
            Err(NotSent::Stop(_)) => self.smtp(&self.token(Some(&token)).await?).await?,
            r => r?,
        };
        let r = smtp.send(&envelope, &o.built.raw).await;
        smtp.abort().await;
        match r {
            Ok(_) => Ok(()),
            Err(e) if e.is_permanent() || e.is_client() => Err(NotSent::Stop(explain(&e))),
            Err(e) if e.is_transient() => Err(NotSent::Later),
            // Lost on the way: it may have come all the same
            Err(_) => Err(NotSent::Stop(
                tr(
                    "Förbindelsen bröts medan mejlet skickades. Titta i Skickat innan du försöker igen.",
                    "The connection was lost while this was being sent. Look in Sent before you try again.",
                )
                .into(),
            )),
        }
    }

    async fn token(&self, not: Option<&Secret>) -> Result<Secret, NotSent> {
        self.login.token(not).await.map_err(|f| match f {
            Fail::Net(_) => NotSent::Later,
            f => NotSent::Stop(f.words().into()),
        })
    }

    /// Connected and logged in, or `Stop` when the server does not want it.
    async fn smtp(&self, token: &Secret) -> Result<AsyncSmtpConnection, NotSent> {
        let s = self.login.provider.endpoints().smtp;
        let why = |e: SmtpError| if e.is_permanent() || e.is_client() { NotSent::Stop(explain(&e)) } else { NotSent::Later };
        // An address without a name: what the computer is called is its own
        let me = ClientId::Ipv4(std::net::Ipv4Addr::LOCALHOST);
        let tls = TlsParameters::new(s.host.clone()).map_err(why)?;
        let at_once = Some(tls.clone()).filter(|_| s.security == Security::Tls);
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
        c.auth(&[Mechanism::Xoauth2], &me).await.map_err(why)?;
        Ok(c)
    }
}

fn explain(e: &SmtpError) -> String {
    let why: String = crate::address::clean(&e.to_string()).chars().take(300).collect();
    format!("{} ({why})", tr("Servern tog inte emot mejlet", "The server did not accept the message"))
}
