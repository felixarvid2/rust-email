//! The AI agent of the LFS build, beside the mail. It is asked with the
//! letters that the question is about and nothing else; the user sees who
//! will read them before the first time; and nothing that it answers is done
//! until the user says so.

use cosmic::Element;
use cosmic::iced::advanced::text::Wrapping;
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::widget::markdown;
use cosmic::iced::{Background, Border, Length};
use cosmic::widget::{Id, button, checkbox, column, container, row, text, text_input};
use futures::SinkExt as _;
use kuvert_core::agent::{self, Setup};
use kuvert_core::ask::{self, Deed, Letter, Reply, Task as Ask};
use kuvert_core::calendar::Event;
use kuvert_core::provider::Provider;
use kuvert_core::query::Query;
use kuvert_core::store::{Account, Op, Role, Row, View};
use kuvert_core::{acp, files, mails, paper, store, sv, tr, when};
use tokio::sync::{mpsc, oneshot};

use crate::app::{App, Message, Task};
use crate::cmd::Cmd;
use crate::post::Post;
use crate::reader::plate;
use crate::style::{Look, act, alpha, choice, color, fill, gap, icon_button, line, quiet, scroll, small, tinted};

/// So many lines of the inbox are looked at in one go.
const TIDY: usize = 30;
/// So many letters are read to answer a question about all the mail.
const MOST_FOUND: usize = 12;
/// With fewer than this the servers are asked too.
const FEW: usize = 4;

#[derive(Debug, Clone)]
pub enum PanelMessage {
    Input(String),
    Submit,
    Ask(Ask),
    /// For the draft that is being written.
    Draft(Ask),
    /// Words to turn into a search.
    Find(String),
    /// The user lets this one read, from now on.
    Agree,
    Decline,
    Text(u64, String),
    /// The conversations that the numbers in the answer stand for.
    Rows(u64, Vec<(i64, String, String)>),
    /// A conversation that an answer is about.
    Show(i64),
    /// Questions are about all the mail, and not only what is on the screen.
    All(bool),
    /// The files are read too.
    Files(bool),
    Done(u64, Result<String, String>),
    Stop,
    Clear,
    Reply(usize, usize),
    Tick(usize, usize, bool),
    Carry(usize),
    Copy(String),
    /// To the calendar that goes with the account, or to a file.
    Calendar(usize, usize, bool),
    Link,
}

pub enum Said {
    You(String),
    Answer(String, markdown::Content),
    Replies(Vec<Reply>),
    Plan(Vec<Planned>, bool),
    /// The conversation, who wrote, what it is about and what they wait for.
    Waiting(Vec<(i64, String, String, String)>),
    /// What an answer is from, by the numbers that it has there.
    Sources(Vec<(usize, i64, String, String)>),
    /// And the account that the letter came to.
    Events(Vec<Event>, Option<Account>),
    Note(String),
    Problem(String),
}

pub struct Planned {
    thread: i64,
    who: String,
    subject: String,
    deed: Deed,
    why: String,
    on: bool,
}

struct Style {
    account: i64,
    to: String,
    signature: String,
}

impl Style {
    /// What the user has sent before. It takes a while when it is much.
    fn letters(self, store: &store::Store) -> Vec<String> {
        let mut v = store.written(self.account, &self.to, ask::MOST_STYLE).unwrap_or_default();
        for s in &mut v {
            // It is put there anyway
            if let Some(t) = s.trim_end().strip_suffix(self.signature.as_str()).filter(|_| !self.signature.is_empty()) {
                *s = t.trim_end().trim_end_matches("--").trim_end().to_string();
            }
        }
        v
    }
}

/// What people have written in the last month, that the user has not
/// answered: the last letter of each conversation. Or, if they are `mine`,
/// what the user has written that nobody has.
#[allow(clippy::type_complexity)]
fn unanswered(
    store: &store::Store,
    account: Option<i64>,
    own: &[String],
    mine: bool,
) -> Result<(Vec<Letter>, Vec<(i64, String, String)>), String> {
    let mut f = store::Filter::new(View::Role(if mine { Role::Sent } else { Role::Inbox }));
    (f.account, f.category, f.limit) = (account, (!mine).then_some(kuvert_core::message::Category::Main), 150);
    let since = when::now() - 30 * 86_400;
    let (mut letters, mut rows) = (vec![], vec![]);
    for r in store.list(&f)?.into_iter().filter(|r| r.date > since) {
        let Some(m) = store.thread(r.thread)?.into_iter().rfind(|m| !mine || m.role != Role::Drafts) else { continue };
        let is_own = own.iter().any(|o| m.head.from.is(o));
        let to_others = || m.head.to.iter().chain(&m.head.cc).any(|a| !own.iter().any(|o| a.is(o)));
        // Nobody has to answer the same day
        let left_out = if mine { !is_own || !to_others() || m.head.date > when::now() - 86_400 } else { is_own || m.flags.answered };
        if m.head.auto || left_out || (mine && store.answered(&m)?) {
            continue;
        }
        // Those with large files take long to get
        let raw = if m.size < 500_000 { store.body(m.id)? } else { None };
        let text = raw.map_or(r.preview, |raw| kuvert_core::message::body(&raw).page.words_for_agent(false));
        letters.push(Letter {
            from: m.head.from.full(),
            to: kuvert_core::address::write_list(&m.head.to),
            date: when::full(m.head.date),
            subject: r.subject.clone(),
            text,
            mine,
            ..Letter::default()
        });
        rows.push((r.thread, r.people, r.subject));
        if rows.len() == TIDY {
            break;
        }
    }
    if rows.is_empty() {
        return Err(match mine {
            true => tr("Allt du har skickat är besvarat.", "All that you have sent is answered."),
            false => tr("Allt är besvarat.", "Everything is answered."),
        }
        .into());
    }
    // The newest last: if it is too much, it is the oldest that is left out
    letters.reverse();
    rows.reverse();
    Ok((letters, rows))
}

/// Whether what is in the files matters to it.
fn reads_files(task: &Ask) -> bool {
    matches!(task, Ask::Summary | Ask::Replies | Ask::Events | Ask::Ask(..) | Ask::Mailbox(..))
}

/// So many files are read for one question.
const MOST_FILES: usize = 6;

/// Reads the files that came with the letters, those of the newest first.
fn read_files(store: &store::Store, letters: &mut [Letter]) -> Result<(), String> {
    let mut left = MOST_FILES;
    for l in letters.iter_mut().rev().filter(|l| l.message != 0) {
        if left == 0 {
            break;
        }
        let Some(raw) = store.body(l.message)? else { continue };
        for a in kuvert_core::message::body(&raw).attachments.iter().filter(|a| readable(a)).take(left) {
            let Some(file) = kuvert_core::message::attachment(&raw, a.index) else { continue };
            left -= 1;
            let words = match paper::apart(&file) {
                Ok(w) if w.is_empty() => "[there are no words in it: it may be a picture]".into(),
                Ok(w) => w,
                Err(_) => "[it could not be read]".into(),
            };
            l.files.push((a.name.clone(), words));
        }
    }
    Ok(())
}

fn readable(a: &kuvert_core::message::Attachment) -> bool {
    !a.inline && a.size <= paper::LARGEST && paper::readable(&a.name, &a.mime)
}

/// The letters that searches find, and the conversations they are in. When
/// there are few on this computer, the servers are asked too.
#[allow(clippy::type_complexity)]
async fn found(
    post: &Post,
    accounts: Vec<i64>,
    account: Option<i64>,
    searches: &[String],
) -> Result<(Vec<Letter>, Vec<(i64, String, String)>), String> {
    let all: Vec<Query> = searches.iter().map(|s| Query::parse(s)).filter(|q| !q.is_empty()).collect();
    let look = |store: store::Store, all: Vec<Query>| async move {
        tokio::task::spawn_blocking(move || store.found(&all, account, MOST_FOUND)).await.map_err(|e| e.to_string())?
    };
    let mut v = look(post.store.clone(), all.clone()).await?;
    if v.len() < FEW
        && let Some(q) = all.first()
    {
        post.search(&accounts, q).await;
        v = look(post.store.clone(), all).await?;
    }
    if v.is_empty() {
        let words = tr("Inga mejl hittades. Det här söktes:", "No messages were found. This was searched for:");
        return Err(format!("{words} {}", searches.join(" · ")));
    }
    // The newest last, as in a conversation
    v.sort_by_key(|m| (m.head.date, m.id));
    let store = post.store.clone();
    let read = move || {
        let (mut letters, mut rows) = (vec![], vec![]);
        for m in v {
            let raw = if m.size < 1_000_000 { store.body(m.id)? } else { None };
            let text = raw.map(|raw| kuvert_core::message::body(&raw).page.words_for_agent(false));
            rows.push((m.thread, format!("{} · {}", m.head.from.short(), when::short(m.head.date)), m.head.title().to_string()));
            letters.push(Letter {
                from: m.head.from.full(),
                to: m.head.to.iter().map(kuvert_core::address::Address::full).collect::<Vec<_>>().join(", "),
                date: when::full(m.head.date),
                subject: m.head.subject.clone(),
                text: text.unwrap_or_else(|| tr("(texten är inte hämtad)", "(the text has not been fetched)").into()),
                message: m.id,
                ..Letter::default()
            });
        }
        Ok((letters, rows))
    };
    tokio::task::spawn_blocking(read).await.map_err(|e| e.to_string())?
}

/// What was changed when a plan was carried out, to be able to go back.
#[derive(Debug, Clone, Default)]
pub struct Tidied {
    pub moved: Vec<(i64, Op)>,
    pub starred: Vec<i64>,
    pub read: Vec<i64>,
    pub snoozed: Vec<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum For {
    Panel,
    Draft,
    Search,
}

struct Running {
    turn: u64,
    task: Ask,
    place: For,
    /// The conversations that the numbers in the answer stand for.
    rows: Vec<(i64, String, String)>,
    text: String,
    stop: Option<oneshot::Sender<()>>,
}

pub struct Panel {
    pub installed: bool,
    pub open: bool,
    input: String,
    said: Vec<Said>,
    running: Option<Running>,
    /// Waits for the user's yes to who will read it.
    waiting: Option<(Ask, For, String)>,
    turn: u64,
    /// What the user has chosen that questions are about.
    all: Option<bool>,
    /// What has been said is not about one conversation, so it stays when
    /// another is opened.
    wide: bool,
}

fn say(m: PanelMessage) -> Message {
    Message::Panel(m)
}

fn input_id() -> Id {
    Id::new("agent")
}

impl Panel {
    pub fn new() -> Self {
        Self {
            installed: agent::installed(),
            open: false,
            input: String::new(),
            said: vec![],
            running: None,
            waiting: None,
            turn: 0,
            all: None,
            wide: false,
        }
    }

    /// Another conversation is open: what was said was about the last one.
    pub fn moved_on(&mut self) {
        if !self.wide && self.running.as_ref().is_none_or(|r| r.place == For::Panel) {
            self.running = None;
            self.waiting = None;
            self.said.clear();
            self.all = None;
        }
    }

    /// What has been asked and answered, to be able to ask more about it.
    fn before(&self) -> Vec<(String, String)> {
        let mut v = vec![];
        let mut asked = None;
        for s in &self.said {
            match s {
                Said::You(q) => asked = Some(q),
                Said::Answer(a, _) => v.extend(asked.take().map(|q| (q.clone(), a.clone()))),
                _ => {}
            }
        }
        v
    }

    pub fn stop_draft(&mut self) {
        if self.running.as_ref().is_some_and(|r| r.place == For::Draft) {
            self.running = None;
        }
    }
}

/// The user's words for who answers: this computer, or a company.
fn who(provider: Option<&str>) -> String {
    provider.map_or_else(|| tr("den här datorn", "this computer").into(), String::from)
}

impl App {
    pub fn toggle_panel(&mut self) -> Task {
        if !self.panel.installed {
            return self.say(tr("AI-agenten finns inte på den här datorn.", "The AI agent is not on this computer."));
        }
        self.panel.open = !self.panel.open;
        if self.panel.open { text_input::focus(input_id()) } else { Task::none() }
    }

    pub fn ask_for(&mut self, c: Cmd) -> Task {
        if !self.panel.installed {
            return self.toggle_panel();
        }
        let task = match c {
            Cmd::Summary => Ask::Summary,
            Cmd::Replies => Ask::Replies,
            Cmd::Translate => Ask::Translate,
            Cmd::Check => Ask::Check,
            Cmd::Events => Ask::Events,
            Cmd::Brief => Ask::Brief,
            Cmd::Waiting => Ask::Waiting,
            Cmd::Silent => Ask::Silent,
            _ => Ask::Sort,
        };
        // One in the list is opened first, so that it is seen what it is about
        let about_one = !matches!(task, Ask::Brief | Ask::Sort | Ask::Waiting | Ask::Silent);
        if about_one && self.open.is_none() {
            let Some(t) = self.cursor else { return self.say(tr("Välj ett mejl först.", "Choose a message first.")) };
            let open = self.open_thread(t);
            return Task::batch([open, self.panel_update(PanelMessage::Ask(task))]);
        }
        self.panel_update(PanelMessage::Ask(task))
    }

    #[allow(clippy::too_many_lines)]
    pub fn panel_update(&mut self, m: PanelMessage) -> Task {
        match m {
            PanelMessage::Input(s) => {
                self.panel.input = s;
                Task::none()
            }
            PanelMessage::Submit => {
                let q = self.panel.input.trim().to_string();
                if q.is_empty() || self.panel.running.is_some() {
                    return Task::none();
                }
                self.panel.input.clear();
                let before = self.panel.before();
                self.begin(if self.asks_all() { Ask::Mailbox(q, before) } else { Ask::Ask(q, before) }, For::Panel)
            }
            PanelMessage::Ask(t) => {
                self.panel.open = true;
                self.begin(t, For::Panel)
            }
            PanelMessage::Draft(t) => self.begin(t, For::Draft),
            PanelMessage::Find(w) => self.begin(Ask::Find(w), For::Search),
            PanelMessage::Agree => {
                let Some((task, place, reader)) = self.panel.waiting.take() else { return Task::none() };
                self.config.agent_reader = Some(reader);
                // What was said to the last one is not for this one
                let task = match task {
                    Ask::Ask(q, _) => Ask::Ask(q, vec![]),
                    Ask::Mailbox(q, _) => Ask::Mailbox(q, vec![]),
                    t => t,
                };
                self.panel.said.clear();
                let t = self.save_config();
                Task::batch([t, self.begin(task, place)])
            }
            PanelMessage::Decline => {
                self.panel.waiting = None;
                self.panel.said.push(Said::Note(tr("Inget skickades.", "Nothing was sent.").into()));
                Task::none()
            }
            PanelMessage::Text(turn, s) => {
                if let Some(r) = self.panel.running.as_mut().filter(|r| r.turn == turn) {
                    r.text.push_str(&s);
                    // Lists for the program are shown when they are whole
                    if r.place == For::Panel && !matches!(r.task, Ask::Replies | Ask::Sort | Ask::Events | Ask::Waiting | Ask::Silent) {
                        let page = markdown::Content::parse(&r.text);
                        match self.panel.said.last_mut() {
                            Some(Said::Answer(t, p)) => (*t, *p) = (r.text.clone(), page),
                            _ => self.panel.said.push(Said::Answer(r.text.clone(), page)),
                        }
                    }
                }
                Task::none()
            }
            PanelMessage::Rows(turn, rows) => {
                if let Some(r) = self.panel.running.as_mut().filter(|r| r.turn == turn) {
                    if matches!(r.task, Ask::Mailbox(..)) {
                        let n = mails(rows.len());
                        self.panel.said.push(Said::Note(if sv() {
                            format!("{n} hittades och läses.")
                        } else {
                            format!("{n} found and read.")
                        }));
                    }
                    r.rows = rows;
                }
                Task::none()
            }
            PanelMessage::Files(on) => {
                self.config.agent_files = on;
                self.save_config()
            }
            PanelMessage::All(on) => {
                self.panel.all = Some(on);
                text_input::focus(input_id())
            }
            PanelMessage::Show(thread) => {
                if self.narrow() {
                    // It would lie on top of what is to be read
                    self.panel.open = false;
                }
                self.open_thread(thread)
            }
            PanelMessage::Done(turn, r) => self.answered(turn, r),
            PanelMessage::Stop => {
                if let Some(s) = self.panel.running.as_mut().and_then(|r| r.stop.take()) {
                    let _ = s.send(());
                }
                Task::none()
            }
            PanelMessage::Clear => {
                self.panel.said.clear();
                self.panel.running = None;
                self.panel.waiting = None;
                (self.panel.wide, self.panel.all) = (false, None);
                Task::none()
            }
            PanelMessage::Reply(i, n) => {
                let words = match self.panel.said.get(i) {
                    Some(Said::Replies(v)) => v.get(n).map(|r| r.text.clone()),
                    _ => None,
                };
                let (Some(words), Some(thread)) = (words, self.open.as_ref().map(|c| c.thread)) else { return Task::none() };
                let t = self.answer(kuvert_core::compose::Kind::Reply, thread);
                Task::batch([t, self.written_by_agent(&words, false)])
            }
            PanelMessage::Tick(i, n, on) => {
                if let Some(Said::Plan(v, false)) = self.panel.said.get_mut(i)
                    && let Some(p) = v.get_mut(n)
                {
                    p.on = on;
                }
                Task::none()
            }
            PanelMessage::Carry(i) => self.carry_out(i),
            PanelMessage::Copy(s) => {
                let t = self.say(tr("Kopierat", "Copied"));
                Task::batch([cosmic::iced::clipboard::write(s), t])
            }
            PanelMessage::Calendar(i, n, file) => {
                let Some(Said::Events(v, account)) = self.panel.said.get(i) else { return Task::none() };
                let Some(e) = v.get(n) else { return Task::none() };
                if !file && let Some(link) = account.as_ref().and_then(|a| e.link(a.provider, &a.email)) {
                    return match crate::app::launch(link.as_str()) {
                        Ok(()) => self.say(tr("Spara händelsen i webbläsaren.", "Save the event in the browser.")),
                        Err(e) => self.say(e),
                    };
                }
                match e.file().and_then(|s| files::save(&format!("{}.ics", e.title), s.as_bytes())) {
                    Ok(p) => self.say(format!("{} {}", tr("Sparad:", "Saved:"), p.display())),
                    Err(e) => self.say(e),
                }
            }
            PanelMessage::Link => self.say(tr(
                "Länkar i agentens svar öppnas inte: de kan komma från mejlet.",
                "Links in the agent's answers are not opened: they may come from the message.",
            )),
        }
    }

    /// How many of the files in the open conversation the agent can read.
    fn open_files(&self) -> usize {
        let read = self.open.iter().flat_map(|c| &c.letters).filter_map(|l| l.read.as_ref());
        read.flat_map(|r| &r.body.attachments).filter(|a| readable(a)).count()
    }

    /// Whether a question is about all the mail.
    fn asks_all(&self) -> bool {
        self.panel.all.unwrap_or(self.open.is_none() || self.panel.wide)
    }

    fn trouble(&mut self, place: For, e: String) -> Task {
        if let Some(w) = self.writing.as_mut().filter(|_| place == For::Draft) {
            w.busy = false;
        }
        if place == For::Panel {
            self.panel.said.push(Said::Problem(e));
            return Task::none();
        }
        self.toast(e, None, 8)
    }

    /// Who will answer is looked up every time: it can be changed at any
    /// time, and then the user is asked again.
    fn begin(&mut self, task: Ask, place: For) -> Task {
        if self.panel.running.is_some() {
            return self.say(tr("Agenten svarar redan på något.", "The agent is already answering something."));
        }
        let setup = match Setup::load() {
            Ok(s) => s,
            Err(e) => return self.trouble(place, e),
        };
        if let Some(p) = setup.provider.as_ref().filter(|_| self.config.agent_only_here) {
            let words = if sv() {
                format!(
                    "Du har valt att mejl bara får läsas på den här datorn, men nu svarar {p}. Kör ai-local on, eller ändra det i inställningarna."
                )
            } else {
                format!(
                    "You have chosen that mail may only be read on this computer, but {p} answers now. Run ai-local on, or change it in the settings."
                )
            };
            return self.trouble(place, words);
        }
        let reader = setup.provider.clone().unwrap_or_default();
        if self.config.agent_reader.as_deref() != Some(&reader) {
            self.panel.waiting = Some((task, place, reader));
            self.panel.open = true;
            return Task::none();
        }
        let secret = match agent::secret() {
            Ok(s) => s,
            Err(e) => return self.trouble(place, e),
        };
        let letters = match self.letters_for(&task, place) {
            Ok(v) => v,
            Err(e) => return self.trouble(place, e),
        };
        let style = self.style_for(&task, place);
        let post = self.post.clone();
        let with_files = self.config.agent_files && reads_files(&task);
        if place == For::Panel {
            let wide = matches!(task, Ask::Mailbox(..) | Ask::Waiting | Ask::Silent | Ask::Brief | Ask::Sort);
            if self.panel.wide && !wide {
                // What was said is about something else than the conversation
                self.panel.said.clear();
            }
            self.panel.wide = wide;
            self.panel.said.push(Said::You(match &task {
                Ask::Ask(q, _) | Ask::Mailbox(q, _) => q.clone(),
                t => t.title().into(),
            }));
            let to = who(setup.provider.as_deref());
            let mut words = match (letters.0.len(), sv()) {
                _ if matches!(task, Ask::Review(..)) && sv() => {
                    format!("Utkastet{} läses av {to}.", if letters.0.is_empty() { "" } else { " och mejlet som det svarar på" })
                }
                _ if matches!(task, Ask::Review(..)) => {
                    format!("The draft{} read by {to}.", if letters.0.is_empty() { " is" } else { " and what it answers are" })
                }
                _ if task == Ask::Waiting && sv() => format!("Obesvarade mejl från den senaste månaden läses av {to}."),
                _ if task == Ask::Waiting => format!("Unanswered messages from the last month are read by {to}."),
                _ if task == Ask::Silent && sv() => format!("Det du har skickat den senaste månaden utan att få svar läses av {to}."),
                _ if task == Ask::Silent => format!("What you have sent in the last month without an answer is read by {to}."),
                _ if matches!(task, Ask::Mailbox(..)) && sv() => {
                    format!("Frågan går till {to}, som säger vad Kuvert ska söka efter och sedan läser det som hittas.")
                }
                _ if matches!(task, Ask::Mailbox(..)) => {
                    format!("The question goes to {to}, who says what Kuvert is to search for, and then reads what is found.")
                }
                (0, true) => format!("Frågan går till {to}."),
                (0, false) => format!("The question goes to {to}."),
                (n, true) => format!("{} läses av {to}.", mails(n)),
                (n, false) => format!("{} read by {to}.", mails(n)),
            };
            if style.is_some() {
                let most = ask::MOST_STYLE;
                words.push_str(&if sv() {
                    format!(" Upp till {most} som du har skrivit följer med, för tonens skull.")
                } else {
                    format!(" Up to {most} that you have written go along, for the tone.")
                });
            }
            let any = |p: &Post| letters.0.iter().any(|l| p.store.files_with(l.message).is_ok_and(|v| v.iter().any(readable)));
            if with_files && (matches!(task, Ask::Mailbox(..)) || post.as_ref().is_some_and(any)) {
                words.push_str(tr(" Bilagor läses också.", " Files are read too."));
            }
            self.panel.said.push(Said::Note(words));
        }
        if let Some(w) = self.writing.as_mut().filter(|_| place == For::Draft) {
            w.busy = true;
        }
        self.panel.turn += 1;
        let turn = self.panel.turn;
        let (stop, stopped) = oneshot::channel();
        self.panel.running = Some(Running { turn, task: task.clone(), place, rows: letters.1, text: String::new(), stop: Some(stop) });
        let (mut letters, account, own) = (letters.0, self.account, self.own());
        let accounts: Vec<i64> = self.accounts.iter().map(|a| a.id).filter(|a| account.is_none_or(|x| x == *a)).collect();
        cosmic::task::stream(cosmic::iced::stream::channel(
            100,
            async move |mut out: cosmic::iced::futures::channel::mpsc::Sender<cosmic::Action<Message>>| {
                let mut stopped = stopped;
                let result = async {
                    let redactor = setup.redactor()?;
                    let mut rows = vec![];
                    if let (Ask::Mailbox(q, before), Some(p)) = (&task, &post) {
                        let first = ask::prompt(&Ask::Searches(q.clone(), before.clone()), &[], &[], &redactor)?;
                        let answer = acp::ask(&setup.url, &secret, &first, mpsc::unbounded_channel().0, &mut stopped).await?;
                        (letters, rows) = found(p, accounts, account, &ask::searches(&answer)).await?;
                    }
                    let url = setup.url;
                    let made = tokio::task::spawn_blocking(move || {
                        if let (Ask::Waiting | Ask::Silent, Some(p)) = (&task, &post) {
                            (letters, rows) = unanswered(&p.store, account, &own, task == Ask::Silent)?;
                        }
                        if let Some(p) = post.as_ref().filter(|_| with_files) {
                            read_files(&p.store, &mut letters)?;
                        }
                        let style = post.zip(style).map(|(p, s)| s.letters(&p.store)).unwrap_or_default();
                        ask::prompt(&task, &letters, &style, &redactor).map(|p| (p, rows))
                    });
                    let (prompt, rows) = made.await.map_err(|e| e.to_string())??;
                    if !rows.is_empty() {
                        let _ = out.send(cosmic::Action::App(say(PanelMessage::Rows(turn, rows)))).await;
                    }
                    let (parts, mut coming) = mpsc::unbounded_channel();
                    let asked = acp::ask(&url, &secret, &prompt, parts, &mut stopped);
                    tokio::pin!(asked);
                    loop {
                        tokio::select! {
                            r = &mut asked => break r,
                            Some(mut s) = coming.recv() => {
                                while let Ok(more) = coming.try_recv() {
                                    s.push_str(&more);
                                }
                                let _ = out.send(cosmic::Action::App(say(PanelMessage::Text(turn, s)))).await;
                            }
                        }
                    }
                }
                .await;
                let _ = out.send(cosmic::Action::App(say(PanelMessage::Done(turn, result)))).await;
            },
        ))
    }

    /// Whose letters to look for, when what is written is to sound like the user.
    fn style_for(&self, task: &Ask, place: For) -> Option<Style> {
        if !self.config.agent_style || !matches!(task, Ask::Write(..) | Ask::Replies) {
            return None;
        }
        let (account, to) = match (place, &self.writing, &self.open) {
            (For::Draft, Some(w), _) => (w.account, w.draft.to.clone()),
            (_, _, Some(c)) => {
                let own = self.own();
                let l = c.answered(&own)?;
                (l.m.account, l.m.head.from.email.clone())
            }
            _ => return None,
        };
        let to = kuvert_core::address::parse_list(&to).into_iter().next().map(|a| a.email).unwrap_or_default();
        let signature = self.account_of(account).map(|a| a.signature.trim().to_string()).unwrap_or_default();
        Some(Style { account, to, signature })
    }

    /// What is sent along: the open conversation, or the lines of the list.
    #[allow(clippy::type_complexity)]
    fn letters_for(&self, task: &Ask, place: For) -> Result<(Vec<Letter>, Vec<(i64, String, String)>), String> {
        let none = Ok((vec![], vec![]));
        if place == For::Search || matches!(task, Ask::Rewrite(..)) {
            return none;
        }
        if place == For::Draft || matches!(task, Ask::Review(..)) {
            // An answer needs what is answered
            let Some(w) = self.writing.as_ref().filter(|w| !w.draft.quote.is_empty()) else { return none };
            let l = Letter {
                from: w.draft.quote_head.clone(),
                subject: w.draft.subject.clone(),
                text: w.draft.quote.clone(),
                ..Letter::default()
            };
            return Ok((vec![l], vec![]));
        }
        if matches!(task, Ask::Waiting | Ask::Silent | Ask::Mailbox(..)) {
            // They are looked for later: it takes a while
            return none;
        }
        if matches!(task, Ask::Brief | Ask::Sort) || self.open.is_none() {
            let store = &self.post.as_ref().ok_or("…")?.store;
            let rows: Vec<Row> = if matches!(task, Ask::Ask(..)) {
                self.rows.iter().take(TIDY).cloned().collect()
            } else {
                let mut f = kuvert_core::store::Filter::new(View::Role(Role::Inbox));
                f.account = self.account;
                f.unread = matches!(task, Ask::Brief);
                f.limit = TIDY;
                store.list(&f)?
            };
            if rows.is_empty() {
                return Err(match task {
                    Ask::Brief => tr("Det finns inga olästa mejl.", "There are no unread messages."),
                    _ => tr("Det finns inga mejl här.", "There are no messages here."),
                }
                .into());
            }
            let letters = rows
                .iter()
                .map(|r| Letter {
                    from: r.from.full(),
                    date: when::full(r.date),
                    subject: r.subject.clone(),
                    text: r.preview.clone(),
                    ..Letter::default()
                })
                .collect();
            return Ok((letters, rows.into_iter().map(|r| (r.thread, r.people, r.subject)).collect()));
        }
        let c = self.open.as_ref().ok_or("…")?;
        let post = self.post.as_ref().ok_or("…")?;
        let all = if c.letters.is_empty() { post.store.thread(c.thread)? } else { c.letters.iter().map(|l| l.m.clone()).collect() };
        let alone = all.len() == 1;
        let own = self.own();
        let mut v = vec![];
        for m in all {
            let known = c.letters.iter().find(|l| l.m.id == m.id).and_then(|l| l.read.clone());
            let (text, notes) = match known {
                // What is quoted is there already, but for the only one
                Some(r) => (r.body.page.words_for_agent(alone), r.notes.iter().map(|n| n.words.clone()).collect()),
                None => match post.store.body(m.id)? {
                    Some(raw) => (kuvert_core::message::body(&raw).page.words_for_agent(alone), vec![]),
                    None => continue,
                },
            };
            let to: Vec<String> = m.head.to.iter().chain(&m.head.cc).map(kuvert_core::address::Address::full).collect();
            v.push(Letter {
                mine: own.iter().any(|o| m.head.from.is(o)),
                from: m.head.from.full(),
                to: to.join(", "),
                date: when::full(m.head.date),
                subject: m.head.subject.clone(),
                text,
                notes,
                message: m.id,
                ..Letter::default()
            });
        }
        if v.is_empty() {
            return Err(tr("Mejlet har inte kommit än.", "The message has not come yet.").into());
        }
        if matches!(task, Ask::Translate | Ask::Check) {
            // Only the last one that somebody else has written
            let last = v.iter().rposition(|l| !l.mine).unwrap_or(v.len() - 1);
            v = vec![v.swap_remove(last)];
        }
        Ok((v, vec![]))
    }

    fn answered(&mut self, turn: u64, r: Result<String, String>) -> Task {
        let Some(run) = self.panel.running.take_if(|r| r.turn == turn) else { return Task::none() };
        let answer = match r {
            Ok(a) => a,
            Err(e) => return self.trouble(run.place, e),
        };
        if answer.trim().is_empty() {
            return self.trouble(run.place, tr("Agenten svarade inget.", "The agent gave no answer.").into());
        }
        let odd = || tr("Svaret gick inte att tolka. Försök igen.", "The answer could not be understood. Try again.").to_string();
        match (run.place, &run.task) {
            (For::Draft, t) => self.written_by_agent(&ask::draft(&answer), matches!(t, Ask::Write(_, true))),
            (For::Search, _) => {
                let q = ask::search(&answer);
                crate::app::message(Message::Find(q))
            }
            (For::Panel, Ask::Replies) => match ask::replies(&answer) {
                Some(v) => {
                    self.panel.said.push(Said::Replies(v));
                    Task::none()
                }
                None => self.trouble(For::Panel, odd()),
            },
            (For::Panel, Ask::Events) => match ask::events(&answer) {
                Some(v) if v.is_empty() => {
                    self.panel.said.push(Said::Note(tr("Det finns inget datum att spara.", "There is no date to keep.").into()));
                    Task::none()
                }
                Some(v) => {
                    let to = self.open.as_ref().and_then(|c| c.letters.last()).map(|l| l.m.account);
                    let account = self.accounts.iter().find(|a| Some(a.id) == to).cloned();
                    self.panel.said.push(Said::Events(v, account));
                    Task::none()
                }
                None => self.trouble(For::Panel, odd()),
            },
            (For::Panel, Ask::Waiting | Ask::Silent) => match ask::waiting(&answer, run.rows.len()) {
                Some(v) if v.is_empty() => {
                    self.panel.said.push(Said::Note(if run.task == Ask::Waiting {
                        tr("Ingen väntar på svar.", "Nobody waits for an answer.").into()
                    } else {
                        tr("Du väntar inte på svar från någon.", "You are not waiting for an answer from anybody.").into()
                    }));
                    Task::none()
                }
                Some(v) => {
                    let all = v.into_iter().filter_map(|(n, why)| run.rows.get(n).cloned().map(|(t, who, what)| (t, who, what, why)));
                    self.panel.said.push(Said::Waiting(all.collect()));
                    Task::none()
                }
                None => self.trouble(For::Panel, odd()),
            },
            (For::Panel, Ask::Sort) => match ask::suggestions(&answer, run.rows.len()) {
                Some(v) if v.is_empty() => {
                    self.panel.said.push(Said::Note(
                        tr("Agenten tycker att allt kan ligga kvar.", "The agent thinks that all of it can stay.").into(),
                    ));
                    Task::none()
                }
                Some(v) => {
                    let plan = v.into_iter().map(|s| {
                        let (thread, who, subject) = run.rows[s.letter].clone();
                        Planned { thread, who, subject, deed: s.deed, why: s.why, on: true }
                    });
                    self.panel.said.push(Said::Plan(plan.collect(), false));
                    Task::none()
                }
                None => self.trouble(For::Panel, odd()),
            },
            (For::Panel, Ask::Mailbox(..)) => {
                let from = ask::sources(&answer, run.rows.len()).into_iter();
                let v: Vec<_> = from.filter_map(|n| run.rows.get(n).cloned().map(|(t, who, what)| (n + 1, t, who, what))).collect();
                if !v.is_empty() {
                    self.panel.said.push(Said::Sources(v));
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// Does what the user has ticked, with the same commands as by hand.
    fn carry_out(&mut self, i: usize) -> Task {
        let Some(Said::Plan(v, done)) = self.panel.said.get_mut(i) else { return Task::none() };
        if std::mem::replace(done, true) {
            return Task::none();
        }
        let of = |d: Deed| -> Vec<i64> { v.iter().filter(|p| p.on && p.deed == d).map(|p| p.thread).collect() };
        let (archive, star, read, snooze) = (of(Deed::Archive), of(Deed::Star), of(Deed::Read), of(Deed::Snooze));
        let (Some(post), accounts) = (self.post.clone(), self.accounts.iter().map(|a| a.id).collect::<Vec<_>>()) else {
            return Task::none();
        };
        let n = archive.len() + star.len() + read.len() + snooze.len();
        let words = if sv() { format!("Klart: {n} samtal") } else { format!("Done: {n} conversations") };
        let open = self.open.as_ref().map(|c| c.thread);
        if open.is_some_and(|t| archive.contains(&t) || snooze.contains(&t)) {
            self.open = None;
        }
        crate::app::blocking(
            move || {
                let s = &post.store;
                // Those in the inbox now: more may have come
                let inbox = |threads: &[i64]| -> Result<Vec<store::Message>, String> {
                    let mut v = vec![];
                    for t in threads {
                        v.extend(s.thread(*t)?.into_iter().filter(|m| m.role == Role::Inbox));
                    }
                    Ok(v)
                };
                let ids = |v: Vec<store::Message>| v.into_iter().map(|m| m.id).collect::<Vec<_>>();
                let mut done = Tidied::default();
                for t in &star {
                    done.starred.extend(inbox(&[*t])?.last().filter(|m| !m.flags.starred).map(|m| m.id));
                }
                s.mark(&done.starred, true, true)?;
                done.read = ids(inbox(&read)?.into_iter().filter(|m| !m.flags.seen).collect());
                s.mark(&done.read, false, true)?;
                let (_, tomorrow) = when::later().into_iter().find(|(_, t)| *t > when::now() + 6 * 3600).ok_or("…")?;
                done.snoozed = ids(inbox(&snooze)?);
                s.snooze(&done.snoozed, Some(tomorrow))?;
                done.moved = s.move_to(&ids(inbox(&archive)?), Role::Archive, crate::app::PATIENCE)?;
                post.work(accounts);
                Ok(done)
            },
            move |result| Message::Tidied(words, result),
        )
    }

    // ── What it looks like ──────────────────────────────────────────────

    pub fn panel_view(&self, look: Look) -> Element<'_, Message> {
        let p = &self.panel;
        let mut top = row::with_capacity(5)
            .push(tinted("kuvert:agent", 20, look.accent_text))
            .push(text::title4(tr("AI-agenten", "The AI agent")).font(cosmic::font::semibold()))
            .push(fill())
            .spacing(9)
            .align_y(Vertical::Center);
        if !p.said.is_empty() {
            top = top.push(icon_button(
                look,
                "edit-clear-symbolic",
                tr("Börja om", "Start again").into(),
                false,
                Some(say(PanelMessage::Clear)),
            ));
        }
        top = top.push(icon_button(look, "window-close-symbolic", tr("Stäng", "Close").into(), false, Some(Message::Do(Cmd::Agent))));
        let mut c = column::with_capacity(p.said.len() + 3).spacing(12).width(Length::Fill);
        if p.said.is_empty() && p.waiting.is_none() {
            c = c.push(self.beginnings(look));
        }
        for (i, s) in p.said.iter().enumerate() {
            c = c.push(said(look, i, s));
        }
        if let Some((_, _, reader)) = &p.waiting {
            c = c.push(consent(look, reader));
        }
        if p.running.as_ref().is_some_and(|r| {
            r.place == For::Panel
                && (r.text.is_empty() || matches!(r.task, Ask::Replies | Ask::Sort | Ask::Events | Ask::Waiting | Ask::Silent))
        }) {
            c = c.push(quiet(look, tr("Agenten tänker …", "The agent is thinking …")));
        }
        let (all, one) = (self.asks_all(), self.open.is_some());
        let field = text_input::text_input(
            match (all, one) {
                (true, _) => tr("Fråga om alla dina mejl", "Ask about all your mail"),
                (_, true) => tr("Fråga om mejlet", "Ask about the message"),
                _ => tr("Fråga om mejlen i listan", "Ask about the mail in the list"),
            },
            p.input.as_str(),
        )
        .id(input_id())
        .on_input(|s| say(PanelMessage::Input(s)))
        .on_submit(|_| say(PanelMessage::Submit))
        .width(Length::Fill);
        let go = if p.running.is_some() {
            icon_button(look, "media-playback-stop-symbolic", tr("Avbryt", "Stop").into(), true, Some(say(PanelMessage::Stop)))
        } else {
            icon_button(
                look,
                "go-up-symbolic",
                tr("Fråga", "Ask").into(),
                true,
                (!p.input.trim().is_empty()).then(|| say(PanelMessage::Submit)),
            )
        };
        // What else there is to ask, once the first answer has taken its place.
        // The row is always there: if the field changed its place it would lose
        // the focus, and what is being written would be taken for commands
        let mut more = row::with_capacity(5).spacing(2);
        if !p.said.is_empty() && p.running.is_none() && p.waiting.is_none() {
            let all: &[Cmd] = if self.open.is_some() {
                &[Cmd::Summary, Cmd::Replies, Cmd::Events, Cmd::Translate, Cmd::Check]
            } else {
                &[Cmd::Brief, Cmd::Waiting, Cmd::Silent, Cmd::Tidy]
            };
            for c in all {
                more = more.push(choice(look, c.title(), false, Message::Do(*c)));
            }
        }
        let about = row::with_capacity(3)
            .push(small(tr("Fråga om", "Ask about")).width(Length::Shrink).class(color(look.dim)))
            .push(choice(
                look,
                if one { tr("Samtalet", "The conversation") } else { tr("Listan", "The list") },
                !all,
                say(PanelMessage::All(false)),
            ))
            .push(choice(look, tr("Alla mejl", "All mail"), all, say(PanelMessage::All(true))))
            .spacing(4)
            .align_y(Vertical::Center);
        // Also always there
        let with: Element<_> = match self.open_files() {
            0 if !all => gap(0.0, 0.0),
            n => {
                let words = match n {
                    1 if !all => tr("Läs bilagan också", "Read the file too"),
                    _ => tr("Läs bilagor också", "Read the files too"),
                };
                row::with_capacity(2)
                    .push(checkbox(self.config.agent_files).on_toggle(|on| say(PanelMessage::Files(on))))
                    .push(small(words).class(color(look.dim)))
                    .spacing(9)
                    .align_y(Vertical::Center)
                    .into()
            }
        };
        let foot = column::with_capacity(4)
            .push(more.wrap())
            .push(with)
            .push(about)
            .push(row::with_capacity(2).push(field).push(go).spacing(6).align_y(Vertical::Center))
            .spacing(6);
        column::with_capacity(3)
            .push(container(top).padding([10, 10, 8, 16]))
            .push(scroll(container(c).padding([4, 16, 12, 16])).anchor_bottom().height(Length::Fill).width(Length::Fill))
            .push(container(foot).padding([6, 12, 14, 12]))
            .height(Length::Fill)
            .into()
    }

    /// What there is to ask, for what is on the screen.
    fn beginnings(&self, look: Look) -> Element<'_, Message> {
        let all: &[(Cmd, &'static str)] = if self.open.is_some() {
            &[
                (Cmd::Summary, tr("Vad handlar det om, vad ska jag göra och när?", "What is it about, what do I have to do, and when?")),
                (Cmd::Replies, tr("Tre svar att välja mellan och ändra i.", "Three answers to choose from and change.")),
                (Cmd::Events, tr("Datum i mejlet, ifyllda i din kalender.", "Dates in the message, filled in in your calendar.")),
                (Cmd::Translate, tr("Hela mejlet, på ditt språk.", "The whole message, in your language.")),
                (Cmd::Check, tr("Vad som talar för och emot att det är bedrägeri.", "What speaks for and against it being a fraud.")),
            ]
        } else {
            &[
                (
                    Cmd::Brief,
                    tr("De olästa på en halv minut, det viktigaste först.", "The unread in half a minute, the most important first."),
                ),
                (
                    Cmd::Waiting,
                    tr(
                        "Obesvarade mejl från den senaste månaden, det mest brådskande först.",
                        "Unanswered messages from the last month, the most pressing first.",
                    ),
                ),
                (
                    Cmd::Silent,
                    tr("Det du har frågat om eller bett om, och inte fått svar på.", "What you have asked for, and got no answer to."),
                ),
                (
                    Cmd::Tidy,
                    tr(
                        "Förslag för varje mejl. Du bockar av, och inget raderas.",
                        "A suggestion for each message. You tick them, and nothing is deleted.",
                    ),
                ),
            ]
        };
        let mut c = column::with_capacity(all.len() + 1).spacing(8);
        for (cmd, more) in all {
            let words = column::with_capacity(2)
                .push(text::body(cmd.title()).font(cosmic::font::semibold()))
                .push(quiet(look, *more))
                .spacing(2)
                .width(Length::Fill);
            let r = row::with_capacity(2)
                .push(tinted(if *cmd == Cmd::Replies { "kuvert:reply" } else { cmd.icon() }, 20, look.accent_text))
                .push(words)
                .spacing(13)
                .align_y(Vertical::Center);
            let [rest, over, down] = look.raised();
            c = c.push(
                button::custom(r)
                    .padding([12, 14])
                    .width(Length::Fill)
                    .class(look.colored(rest, over, down, look.text, look.m + 2.0))
                    .on_press(Message::Do(*cmd)),
            );
        }
        let safe = tr(
            "Agenten läser bara det du frågar om, har inga verktyg här och kan varken skicka eller ta bort. Koder, lösenord och länkars innehåll tas bort först.",
            "The agent only reads what you ask about, has no tools here, and can neither send nor delete. Codes, passwords and what is in links are taken out first.",
        );
        c.push(quiet(look, safe)).into()
    }
}

fn consent<'a>(look: Look, reader: &str) -> Element<'a, Message> {
    let here = reader.is_empty();
    let words = match (here, sv()) {
        (true, true) => "Modellen körs på den här datorn. Mejlen du frågar om lämnar den inte.".into(),
        (true, false) => "The model runs on this computer. The mail that you ask about does not leave it.".into(),
        (false, true) => format!(
            "Mejlen du frågar om skickas till {reader}, som då kan läsa dem. Andra människor har skrivit dem, så fundera på om de vore med på det. Du blir tillfrågad igen om någon annan ska svara."
        ),
        (false, false) => format!(
            "The mail that you ask about is sent to {reader}, who can then read it. Other people have written it, so consider whether they would mind. You are asked again if somebody else is to answer."
        ),
    };
    let title = if here {
        tr("Får agenten läsa?", "May the agent read?").to_string()
    } else {
        format!("{} {reader}?", tr("Skicka till", "Send to"))
    };
    let c = column::with_capacity(3)
        .push(text::heading(title))
        .push(text::body(words).wrapping(Wrapping::Word))
        .push(
            row::with_capacity(2)
                .push(act(look, None, tr("Ja, fortsätt", "Yes, go on"), true, Some(say(PanelMessage::Agree))))
                .push(act(look, None, tr("Nej", "No"), false, Some(say(PanelMessage::Decline))))
                .spacing(8),
        )
        .spacing(12);
    container(c)
        .padding(16)
        .width(Length::Fill)
        .class(look.framed(alpha(look.accent, 0.10), look.m + 2.0, alpha(look.accent, 0.4), 1.0))
        .into()
}

fn said(look: Look, i: usize, s: &Said) -> Element<'_, Message> {
    match s {
        Said::You(q) => {
            let bubble = container(text::body(q.as_str()).wrapping(Wrapping::WordOrGlyph))
                .padding([9, 14])
                .class(look.plate(alpha(look.accent, if look.dark { 0.22 } else { 0.18 }), 14.0));
            container(bubble).width(Length::Fill).align_x(Horizontal::Right).padding([0, 0, 0, 34]).into()
        }
        Said::Note(n) => quiet(look, n.as_str()),
        Said::Problem(p) => plate(look, look.warn, "dialog-warning-symbolic", p.clone(), None),
        Said::Answer(all, page) => {
            let copy = icon_button(
                look,
                "edit-copy-symbolic",
                tr("Kopiera svaret", "Copy the answer").into(),
                false,
                Some(say(PanelMessage::Copy(all.clone()))),
            );
            column::with_capacity(2).push(written(look, page)).push(copy).spacing(4).into()
        }
        Said::Replies(v) => {
            let mut c = column::with_capacity(v.len()).spacing(8);
            for (n, r) in v.iter().enumerate() {
                let words = column::with_capacity(2)
                    .push(text::body(r.title.as_str()).font(cosmic::font::semibold()).class(color(look.accent_text)))
                    .push(text::body(r.text.as_str()).wrapping(Wrapping::WordOrGlyph))
                    .spacing(5)
                    .width(Length::Fill);
                let [rest, over, down] = look.raised();
                c = c.push(
                    button::custom(words)
                        .padding([12, 14])
                        .width(Length::Fill)
                        .class(look.colored(rest, over, down, look.text, look.m + 2.0))
                        .on_press(say(PanelMessage::Reply(i, n))),
                );
            }
            c.push(quiet(look, tr("Tryck på ett för att ändra och skicka det själv.", "Press one to change it and send it yourself.")))
                .into()
        }
        Said::Events(v, account) => {
            let label = match account.as_ref().map(|a| a.provider) {
                Some(Provider::Google) => tr("Öppna i Google Kalender", "Open in Google Calendar"),
                Some(Provider::Microsoft) => tr("Öppna i Outlook-kalendern", "Open in the Outlook calendar"),
                None => "",
            };
            let mut c = column::with_capacity(v.len() + 1).spacing(8);
            for (n, e) in v.iter().enumerate() {
                let mut words = column::with_capacity(4)
                    .push(text::body(e.title.as_str()).font(cosmic::font::semibold()).wrapping(Wrapping::WordOrGlyph))
                    .push(text::body(e.when()))
                    .spacing(3);
                if !e.place.is_empty() {
                    words = words.push(quiet(look, e.place.as_str()));
                }
                let mut r = row::with_capacity(2).spacing(6).align_y(Vertical::Center);
                if !label.is_empty() {
                    r = r.push(act(look, None, label, true, Some(say(PanelMessage::Calendar(i, n, false)))));
                }
                let r = r.push(icon_button(
                    look,
                    "folder-download-symbolic",
                    tr("Spara som fil", "Save as a file").into(),
                    false,
                    Some(say(PanelMessage::Calendar(i, n, true))),
                ));
                let one = words.push(container(r).padding([6, 0, 0, 0]));
                c = c.push(container(one).padding(14).width(Length::Fill).class(look.framed(
                    look.raised()[0],
                    look.m + 2.0,
                    look.line,
                    1.0,
                )));
            }
            c.push(quiet(look, tr("Agenten kan läsa fel. Jämför med mejlet.", "The agent can be wrong. Compare with the message."))).into()
        }
        Said::Plan(v, done) => plan(look, i, v, *done),
        Said::Sources(v) => {
            let mut c = column::with_capacity(v.len()).spacing(2).width(Length::Fill);
            for (n, thread, who, subject) in v {
                let words = column::with_capacity(2)
                    .push(line(subject.as_str()).size(13.5).font(cosmic::font::semibold()))
                    .push(small(who.as_str()).class(color(look.dim)))
                    .spacing(1)
                    .width(Length::Fill);
                let r = row::with_capacity(2)
                    .push(small(n.to_string()).width(22.0).font(cosmic::font::semibold()).class(color(look.accent_text)))
                    .push(words)
                    .align_y(Vertical::Center);
                let b = button::custom(r).padding([7, 10]).width(Length::Fill).class(look.flat(false, look.m));
                c = c.push(b.on_press(say(PanelMessage::Show(*thread))));
            }
            container(c).padding(4).width(Length::Fill).class(look.framed(look.raised()[0], look.m + 2.0, look.line, 1.0)).into()
        }
        Said::Waiting(v) => {
            let mut c = column::with_capacity(v.len()).spacing(2).width(Length::Fill);
            for (thread, who, subject, why) in v {
                let words = column::with_capacity(3)
                    .push(line(who.as_str()).font(cosmic::font::semibold()))
                    .push(small(subject.as_str()))
                    .push(small(why.as_str()).wrapping(Wrapping::WordOrGlyph).class(color(look.accent_text)))
                    .spacing(1)
                    .width(Length::Fill);
                let b = button::custom(words).padding([8, 10]).width(Length::Fill).class(look.flat(false, look.m));
                c = c.push(b.on_press(say(PanelMessage::Show(*thread))));
            }
            container(c).padding(4).width(Length::Fill).class(look.framed(look.raised()[0], look.m + 2.0, look.line, 1.0)).into()
        }
    }
}

fn plan(look: Look, i: usize, v: &[Planned], done: bool) -> Element<'_, Message> {
    let mut c = column::with_capacity(v.len() + 1).spacing(10).width(Length::Fill);
    for (n, p) in v.iter().enumerate() {
        let words = column::with_capacity(3)
            .push(
                row::with_capacity(2)
                    .push(line(p.deed.words()).font(cosmic::font::semibold()).class(color(look.accent_text)).width(Length::Shrink))
                    .push(line(p.who.as_str()).width(Length::Fill))
                    .spacing(8),
            )
            .push(small(p.subject.as_str()))
            .push(small(p.why.as_str()).class(color(look.dim)))
            .spacing(1)
            .width(Length::Fill);
        let mut b = checkbox(p.on);
        if !done {
            b = b.on_toggle(move |on| say(PanelMessage::Tick(i, n, on)));
        }
        c = c.push(row::with_capacity(2).push(b).push(words).spacing(11).align_y(Vertical::Center));
    }
    let n = v.iter().filter(|p| p.on).count();
    c = if done {
        c.push(quiet(look, tr("Det är gjort.", "It is done.")))
    } else {
        let label = if sv() { format!("Gör det för {n}") } else { format!("Do it for {n}") };
        c.push(act(look, None, label, true, (n > 0).then(|| say(PanelMessage::Carry(i)))))
    };
    container(c).padding(14).width(Length::Fill).class(look.framed(look.raised()[0], look.m + 2.0, look.line, 1.0)).into()
}

/// The agent's words. Links are not followed and pictures not fetched: a
/// letter may have put them there.
struct Page;

impl<'a> markdown::Viewer<'a, Message, cosmic::Theme, cosmic::Renderer> for Page {
    fn on_link_click(_: markdown::Uri) -> Message {
        say(PanelMessage::Link)
    }
}

fn written(look: Look, page: &markdown::Content) -> Element<'_, Message> {
    let style = markdown::Style {
        font: cosmic::font::default(),
        inline_code_highlight: markdown::Highlight {
            background: Background::Color(look.press),
            border: Border { radius: 4.0.into(), ..Border::default() },
        },
        inline_code_padding: [0, 3].into(),
        inline_code_color: look.text,
        inline_code_font: cosmic::font::mono(),
        code_block_font: cosmic::font::mono(),
        link_color: look.text,
    };
    let sizes = markdown::Settings {
        h1_size: 18.into(),
        h2_size: 16.into(),
        h3_size: 15.into(),
        h4_size: 14.into(),
        h5_size: 14.into(),
        h6_size: 14.into(),
        code_size: 12.into(),
        spacing: 9.into(),
        ..markdown::Settings::with_text_size(14, style)
    };
    markdown::view_with(page.items(), sizes, &Page)
}
