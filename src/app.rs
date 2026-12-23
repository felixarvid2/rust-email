//! What the window knows, and what happens when something is done in it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use cosmic::app::Core;
use cosmic::app::CosmicFlags;
use cosmic::iced::clipboard::dnd::{DndEvent, OfferEvent};
use cosmic::iced::keyboard::key::Named;
use cosmic::iced::keyboard::{self, Key, Modifiers};
use cosmic::iced::widget::scrollable::AbsoluteOffset;
use cosmic::iced::{Subscription, event, window};
use cosmic::widget::{Id, text_input};
use cosmic::{Application, Element};
use kuvert_core::config::Config;
use kuvert_core::engine::{Command, Event, State};
use kuvert_core::message::{self, Auth, Category};
use kuvert_core::query::Query;
use kuvert_core::store::{self, Account, Counts, Filter, Folder, Op, Opened, Outgoing, Role, Row, Saved, View};
use kuvert_core::{codes, compose, mails, sv, tr, trust, when};

use crate::cmd::Cmd;
use crate::dialogs::{Always, Dialog, DialogMessage};
use crate::filed::FilesMessage;
use crate::login::{LoginMessage, LoginPage};
use crate::palette::{Palette, PaletteMessage};
use crate::panel::{Panel, PanelMessage};
use crate::post::{Job, Parcel, Post};
use crate::reader::{Conversation, ReadLetter, ReaderMessage};
use crate::seek::{Seek, SeekMessage};
use crate::view::Spot;
use crate::write::{WriteMessage, Writing};
use crate::{notify, view};

pub type Task = cosmic::app::Task<Message>;

/// Seconds that a moved message stays here only, so that it can be taken back
/// before the server hears of it.
pub const PATIENCE: i64 = 6;
const PAGE: usize = 60;
/// When all are chosen.
const MANY: usize = 5000;
/// The window, at first and at the least.
pub const SIZE: (f32, f32) = (1280.0, 820.0);
pub const LEAST: (f32, f32) = (420.0, 360.0);
/// What another start of the program may ask of the one that runs.
pub const QUIT: &str = "quit";

#[derive(Debug, Clone, Default)]
pub struct Flags {
    /// A mailto address, a file, or QUIT.
    pub args: Vec<String>,
    /// Without a window.
    pub hidden: bool,
}

impl CosmicFlags for Flags {
    type SubCommand = String;
    type Args = Vec<String>;

    fn action(&self) -> Option<&String> {
        self.args.first()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Mail(View),
    Drafts,
    Outbox,
    /// All the files that came with the mail.
    Files,
}

pub const INBOX: Place = Place::Mail(View::Role(Role::Inbox));

/// What the disk says, when it has been asked.
#[derive(Debug, Clone, Default)]
pub struct Fresh {
    turn: u64,
    /// How many there could be.
    limit: usize,
    accounts: Vec<Account>,
    folders: Vec<Folder>,
    counts: Counts,
    rows: Vec<Row>,
    saved: Vec<Saved>,
    outbox: Vec<Outgoing>,
    searches: Vec<store::Template>,
    files: Vec<store::Filed>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Nothing,
    Ready(Parcel<Post>, Opened),
    Locked(String),
    TryAgain,
    Engine(Event),
    Added(Result<i64, String>),
    Removed(Result<(), String>),
    Fresh(Result<Arc<Fresh>, String>),
    Read(i64, Result<(usize, Vec<ReadLetter>), String>),
    Do(Cmd),
    /// For one line in the list, whatever is chosen.
    DoTo(Cmd, i64),
    /// A key; whether something in the window has taken it; and what it
    /// writes, which the key alone does not tell (Shift+7 is / in Swedish).
    Key(Key, Modifiers, bool, Option<String>),
    Go(Place),
    Account(Option<i64>),
    Fold(i64),
    Tab(Category),
    OnlyUnread(bool),
    Open(i64),
    Choose(i64),
    ChooseNone,
    /// All in the trash, or among the spam, is to be deleted.
    Empty,
    /// All of it has come from the server, or that takes too long.
    /// `EmptyNow` with the number of the toast that says that it waits.
    EmptyNow(u64),
    Emptying(Result<(Vec<i64>, Vec<i64>, bool), String>),
    /// A line in the list is dragged, to one of the places in the sidebar.
    Drag(i64),
    DragOver(Spot, bool),
    DropOn(Spot),
    DragEnd,
    Held(keyboard::Modifiers),
    Hover(i64, bool),
    Scrolled(f32, f32, f32),
    OpenSaved(i64),
    DropSaved(i64),
    TakeBack(i64),
    SendNow(i64),
    Find(String),
    /// The same, and the user goes on writing there.
    FindWith(String),
    /// For what was written then.
    FindPeople(String, Vec<kuvert_core::address::Address>),
    Seek(SeekMessage),
    Files(FilesMessage),
    /// Somebody that there is mail from: who, and what is known.
    Who(kuvert_core::address::Address),
    Person(Box<Result<store::Person, String>>),
    Loose(Result<crate::loose::Found, String>),
    /// A conversation, from a dialog.
    GoTo(i64),
    /// Goes on with the draft that was left.
    Resume,
    Unpark,
    /// Asks what the search is to be called.
    KeepSearch,
    DropSearch(i64),
    FindSubmit,
    FindClose,
    Moved {
        words: String,
        result: Result<Vec<(i64, Op)>, String>,
    },
    Tidied(String, Result<crate::panel::Tidied, String>),
    Ruled(String, Undo),
    Done(Result<(), String>),
    Menu(Option<Menu>),
    SnoozeUntil(i64),
    MoveInto(i64),
    Teach(Category),
    /// An address, and the conversations that go to the spam with it.
    Block(String, Vec<i64>),
    /// Whether it was, and what was moved.
    Blocked(String, Result<(bool, Vec<(i64, Op)>), String>),
    Discarded(i64, Result<Discarded, String>),
    Muted(Vec<i64>, Result<Vec<(i64, Op)>, String>),
    HideToast(u64),
    UndoToast,
    Tick,
    /// With what they say.
    New(Vec<(store::Message, String)>),
    Show(Option<String>),
    /// Read, and maybe archived, from what the desktop showed.
    Handled(i64, i64, bool),
    Pressed(i64, Option<String>),
    Focused(bool),
    Reader(ReaderMessage),
    Write(WriteMessage),
    Panel(PanelMessage),
    Palette(PaletteMessage),
    Dialog(DialogMessage),
    Login(LoginMessage),
    /// The window is closed.
    Close,
    Closed(window::Id),
    /// One is asked to close.
    Leave(window::Id),
    QuitNow,
}

/// A list that has been opened from a button.
#[derive(Debug, Clone, PartialEq)]
pub enum Menu {
    /// For the conversation.
    More,
    /// For one line in the list.
    Row(i64),
    /// For one message.
    Letter(i64),
    /// When to send.
    Later,
    /// Which account to send from.
    From,
    /// When to tell that nobody has answered.
    Remind,
    Templates,
}

pub enum Overlay {
    Palette(Palette),
    Dialog(Box<Dialog>),
}

/// What just happened, in a few words at the bottom of the window.
/// The user wants to empty a folder, and what is in it is not known yet.
#[derive(Debug)]
struct Emptying {
    toast: u64,
    place: Place,
    all: Vec<(i64, i64)>,
    /// Those that are waited for.
    left: Vec<i64>,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub undo: Option<Undo>,
}

/// The draft, if it was only here, and what was moved on the server.
pub type Discarded = (Option<Box<compose::Draft>>, Vec<(i64, Op)>);

#[derive(Debug, Clone)]
pub enum Undo {
    Move(Vec<(i64, Op)>),
    /// And what was archived with it.
    Send(i64, Vec<(i64, Op)>),
    Snooze(Vec<i64>),
    Block(String, Vec<(i64, Op)>),
    /// Only the last newsletter from there was to be kept.
    OnlyLast(String, Vec<(i64, Op)>),
    /// A sender whose mail always goes to a folder.
    Rule(i64, String, Option<i64>, Vec<(i64, Op)>),
    Mute(Vec<i64>, Vec<(i64, Op)>),
    /// A draft that was thrown away, and what it was begun from.
    Discard(i64, Option<Box<compose::Draft>>, Vec<(i64, Op)>),
    Tidied(crate::panel::Tidied),
    /// Which draft, and its subject and text before the agent changed it.
    Draft(u64, String, String),
    /// A word that was said to be right.
    Learn(String),
    /// The name of a kept search, and what is looked for.
    Search(String, String),
}

/// A draft that was put away: which, what it is about, and the line and
/// column where the user was.
#[derive(Clone)]
pub struct Left {
    pub id: i64,
    pub about: String,
    pub at: (usize, usize),
}

pub struct Find {
    pub text: String,
    /// Servers that are still looking.
    pub busy: usize,
    pub asked: bool,
    pub trouble: Option<String>,
    /// Those that the last word can be the name of.
    pub people: Vec<kuvert_core::address::Address>,
}

pub struct App {
    pub core: Core,
    pub config: Config,
    pub post: Option<Post>,
    /// Why the mail cannot be opened.
    pub locked: Option<String>,
    pub accounts: Vec<Account>,
    pub folders: Vec<Folder>,
    pub counts: Counts,
    pub states: HashMap<i64, State>,
    pub place: Place,
    pub account: Option<i64>,
    pub folded: HashSet<i64>,
    pub tab: Category,
    pub only_unread: bool,
    pub rows: Vec<Row>,
    pub saved: Vec<Saved>,
    /// The one of them that the keys are at.
    pub draft_at: Option<i64>,
    pub outbox: Vec<Outgoing>,
    limit: usize,
    /// Of the filter; what comes for an older one is not shown.
    turn: u64,
    refreshing: bool,
    again: bool,
    pub loaded: bool,
    /// How far down the list is, how much of it is seen, and its height.
    pub scrolled: (f32, f32, f32),
    pub find: Option<Find>,
    pub searches: Vec<store::Template>,
    pub seek: Option<Seek>,
    pub files: crate::filed::Page,
    pub chosen: HashSet<i64>,
    /// Until those that were not in the list are there too.
    choosing_all: bool,
    /// The place that is to be emptied, and the folders that are still coming.
    emptying: Option<Emptying>,
    dragged: Vec<i64>,
    pub over: Option<Spot>,
    /// The keys that are held down when something is pressed.
    held: keyboard::Modifiers,
    pub cursor: Option<i64>,
    pub hover: Option<i64>,
    pub open: Option<Conversation>,
    /// To be done when the conversation is there.
    pub then: Option<(compose::Kind, i64)>,
    /// A draft on the server that is being fetched, to be opened.
    pub going_on: Option<i64>,
    pub writing: Option<Writing>,
    /// The last draft that was put away, and what it is about.
    pub left: Option<Left>,
    /// The same, when it was left to read something else.
    pub parked: Option<Left>,
    pub panel: Panel,
    pub overlay: Option<Overlay>,
    pub menu: Option<Menu>,
    pub toast: Option<Toast>,
    pub login: Option<LoginPage>,
    /// Accounts that have to log in again before they can send.
    pub no_smtp: HashSet<i64>,
    next_id: u64,
    pub width: f32,
    height: f32,
    pub sidebar: bool,
    /// It is shown for a moment, where there is no room for it otherwise.
    pub peek: bool,
    /// A g was pressed, and a place is to follow.
    after_g: bool,
    focused: bool,
    /// Those that are to go before the end, and the draft with a minus: they
    /// are numbered apart.
    quitting: Option<Vec<i64>>,
    /// It has been told that a draft cannot be kept.
    would_lose: bool,
    pub blocked: Vec<kuvert_core::address::Address>,
    pub rules: Vec<(i64, String, i64)>,
    pub templates: Vec<store::Template>,
    pub groups: Vec<store::Template>,
    pub autostart: bool,
    /// Addresses to write to are opened here.
    pub standard: bool,
    /// None until something is written, or when there is no dictionary.
    pub speller: Option<Arc<kuvert_core::spell::Speller>>,
    /// When the clocks were last looked at, to notice that the computer has slept.
    clocks: (i64, std::time::Instant),
    /// From the command line, for when there is an account.
    /// A mailto address or a file, until there is somewhere to show it.
    mailto: Option<String>,
    /// A message that is a file.
    pub loose: Option<crate::loose::Loose>,
}

pub fn list_id() -> Id {
    Id::new("list")
}

pub fn find_id() -> Id {
    Id::new("find")
}

pub fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) -> Message + Send + 'static) -> Task {
    cosmic::task::future(async move { cosmic::Action::App(tokio::task::spawn_blocking(f).await.map_or(Message::Nothing, done)) })
}

pub fn future(f: impl Future<Output = Message> + Send + 'static) -> Task {
    cosmic::task::future(async move { cosmic::Action::App(f.await) })
}

pub fn message(m: Message) -> Task {
    cosmic::task::message(cosmic::Action::App(m))
}

pub fn unfocus() -> Task {
    cosmic::iced::runtime::task::widget(cosmic::iced::advanced::widget::operation::focusable::unfocus())
}

/// Opens an address or a file with the program that the desktop has for it.
/// What is opened is always a whole address or path, never an option.
pub fn launch(what: impl AsRef<std::ffi::OsStr>) -> Result<(), String> {
    let mut c = std::process::Command::new("xdg-open");
    c.arg(what).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let mut child = c.spawn().map_err(|e| format!("xdg-open: {e}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

impl Application for App {
    type Executor = cosmic::executor::Default;
    type Flags = Flags;
    type Message = Message;
    const APP_ID: &'static str = "se.kuvert.Kuvert";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, flags: Flags) -> (Self, Task) {
        core.set_keyboard_nav(false);
        // The sidebar is our own, inside the content
        core.nav_bar_set_toggled(false);
        let app = App {
            core,
            config: Config::load(),
            post: None,
            locked: None,
            accounts: vec![],
            folders: vec![],
            counts: Counts::default(),
            states: HashMap::new(),
            place: INBOX,
            account: None,
            folded: HashSet::new(),
            tab: Category::Main,
            only_unread: false,
            rows: vec![],
            saved: vec![],
            draft_at: None,
            outbox: vec![],
            limit: PAGE,
            turn: 0,
            refreshing: false,
            again: false,
            loaded: false,
            scrolled: (0.0, 600.0, 0.0),
            find: None,
            searches: vec![],
            seek: None,
            files: crate::filed::Page::default(),
            speller: None,
            chosen: HashSet::new(),
            choosing_all: false,
            emptying: None,
            held: keyboard::Modifiers::empty(),
            dragged: vec![],
            over: None,
            cursor: None,
            hover: None,
            open: None,
            then: None,
            going_on: None,
            writing: None,
            left: None,
            parked: None,
            panel: Panel::new(),
            overlay: None,
            menu: None,
            toast: None,
            login: None,
            no_smtp: HashSet::new(),
            next_id: 1,
            width: 1280.0,
            height: 800.0,
            sidebar: true,
            peek: false,
            after_g: false,
            focused: true,
            quitting: None,
            would_lose: false,
            blocked: vec![],
            rules: vec![],
            templates: vec![],
            groups: vec![],
            autostart: kuvert_core::config::autostart(),
            standard: kuvert_core::standard::is_ours(),
            clocks: (when::now(), std::time::Instant::now()),
            loose: None,
            mailto: flags.args.into_iter().next(),
        };
        if app.mailto.as_deref() == Some(QUIT) {
            return (app, cosmic::iced::exit());
        }
        (app, begin())
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            event::listen_with(|e, status, id| match e {
                cosmic::iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, text, .. }) => {
                    let captured = status == event::Status::Captured;
                    let written = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)).map(|t| t.to_string());
                    // What a field has no use for itself
                    let shortcut = modifiers.control() && matches!(&key, Key::Character(c) if !"acvxyz".contains(&c.to_lowercase()));
                    let enter = modifiers.control() && key == Key::Named(Named::Enter);
                    let always = shortcut || enter || key == Key::Named(Named::Escape);
                    (!captured || always).then_some(Message::Key(key, modifiers, captured && !shortcut, written))
                }
                cosmic::iced::Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => Some(Message::Held(m)),
                // The fields keep this to themselves
                cosmic::iced::Event::Dnd(DndEvent::Offer(_, OfferEvent::Leave)) => {
                    Some(Message::Write(crate::write::WriteMessage::Over(false)))
                }
                cosmic::iced::Event::Window(window::Event::CloseRequested) => Some(Message::Leave(id)),
                cosmic::iced::Event::Window(window::Event::Closed) => Some(Message::Closed(id)),
                cosmic::iced::Event::Window(window::Event::Focused) => Some(Message::Focused(true)),
                cosmic::iced::Event::Window(window::Event::Unfocused) => Some(Message::Focused(false)),
                _ => None,
            }),
            cosmic::iced::time::every(Duration::from_secs(15)).map(|_| Message::Tick),
        ])
    }

    fn update(&mut self, m: Message) -> Task {
        let t = self.handle(m);
        if self.overlay.is_none() {
            // It can be large
            self.loose = None;
        }
        t
    }

    fn view(&self) -> Element<'_, Message> {
        self.window()
    }

    fn header_start(&self) -> Vec<Element<'_, Message>> {
        self.header_left()
    }

    fn header_center(&self) -> Vec<Element<'_, Message>> {
        self.header_middle()
    }

    fn header_end(&self) -> Vec<Element<'_, Message>> {
        self.header_right()
    }

    /// Menus and what is dragged are surfaces too, and tell their size here.
    fn on_window_resize(&mut self, id: window::Id, width: f32, height: f32) {
        if self.core.main_window_id() == Some(id) {
            (self.width, self.height) = (width, height);
        }
    }

    fn on_app_exit(&mut self) -> Option<Message> {
        Some(Message::Close)
    }

    /// One that is just being closed.
    fn view_window(&self, _: window::Id) -> Element<'_, Message> {
        cosmic::widget::space().into()
    }

    /// Kuvert was started once more: with a message to write, or not.
    fn dbus_activation(&mut self, m: cosmic::dbus_activation::Message) -> Task {
        use cosmic::dbus_activation::Details;
        if matches!(&m.msg, Details::ActivateAction { action, .. } if action == QUIT) {
            return self.quit();
        }
        let link = match m.msg {
            Details::Activate => None,
            Details::Open { url } => url.into_iter().map(String::from).find(|u| to_show(u)),
            Details::ActivateAction { action, .. } => Some(action).filter(|a| to_show(a)),
        };
        let show = self.show(m.activation_token);
        match link {
            Some(l) if is_file(&l) => Task::batch([show, self.open_link(&l)]),
            Some(l) => Task::batch([show, self.write_to(&l)]),
            None => show,
        }
    }
}

fn is_file(link: &str) -> bool {
    link.starts_with("file:")
}

fn to_show(link: &str) -> bool {
    link.to_lowercase().starts_with("mailto:") || is_file(link)
}

fn begin() -> Task {
    cosmic::task::stream(futures::StreamExt::map(crate::post::run(), cosmic::Action::App))
}

impl App {
    pub fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn say(&mut self, text: impl Into<String>) -> Task {
        self.toast(text.into(), None, 5)
    }

    pub fn toast(&mut self, text: String, undo: Option<Undo>, seconds: u64) -> Task {
        let id = self.id();
        self.toast = Some(Toast { id, text, undo });
        future(async move {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            Message::HideToast(id)
        })
    }

    pub fn ask(&mut self, d: Dialog) -> Task {
        self.menu = None;
        let t = d.start();
        self.overlay = Some(Overlay::Dialog(Box::new(d)));
        t
    }

    pub fn account_of(&self, id: i64) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    /// The user's own addresses.
    pub fn own(&self) -> Vec<String> {
        self.accounts.iter().flat_map(|a| std::iter::once(a.email.clone()).chain(a.others())).collect()
    }

    pub fn save_config(&mut self) -> Task {
        match self.config.save() {
            Ok(()) => Task::none(),
            Err(e) => self.say(e),
        }
    }

    // ── What the disk says ──────────────────────────────────────────────

    /// The inbox parted in tabs is what is shown.
    pub fn parted(&self) -> bool {
        self.config.split && self.place == INBOX && self.find.is_none()
    }

    fn filter(&self) -> Filter {
        let view = match self.place {
            Place::Mail(v) if self.find.is_none() => v,
            _ => View::Everywhere,
        };
        Filter {
            view,
            account: self.account.filter(|_| !matches!(view, View::Folder(_))),
            category: self.parted().then_some(self.tab),
            unread: self.only_unread,
            query: self.find.as_ref().map(|f| Query::parse(&f.text)).unwrap_or_default(),
            limit: self.limit,
        }
    }

    pub fn refresh(&mut self) -> Task {
        let Some(post) = &self.post else { return Task::none() };
        if self.refreshing {
            self.again = true;
            return Task::none();
        }
        self.refreshing = true;
        let (store, filter, turn) = (post.store.clone(), self.filter(), self.turn);
        let (place, looking) = (self.place, self.find.is_some());
        let (sort, words) = (self.files.sort, self.files.words.clone());
        let read = move || {
            let mut f = Fresh {
                turn,
                limit: filter.limit,
                accounts: store.accounts()?,
                folders: store.folders()?,
                counts: store.counts()?,
                outbox: store.outbox()?,
                searches: store.searches()?,
                ..Fresh::default()
            };
            match place {
                Place::Drafts if !looking => f.saved = store.drafts()?,
                Place::Outbox if !looking => {}
                Place::Files if !looking => f.files = store.files(filter.account, sort, &words, filter.limit)?,
                _ => f.rows = store.list(&filter)?,
            }
            Ok(Arc::new(f))
        };
        blocking(read, Message::Fresh)
    }

    /// Something else is to be shown in the list.
    pub fn turn_page(&mut self) -> Task {
        self.turn += 1;
        self.limit = PAGE;
        self.loaded = false;
        self.choose_none();
        self.hover = None;
        self.menu = None;
        self.scrolled.0 = 0.0;
        let top = cosmic::iced::widget::operation::scroll_to(list_id(), AbsoluteOffset { x: 0.0, y: 0.0 });
        Task::batch([self.refresh(), top])
    }

    fn fresh(&mut self, r: Result<Arc<Fresh>, String>) -> Task {
        self.refreshing = false;
        let mut tasks = vec![];
        if std::mem::take(&mut self.again) {
            tasks.push(self.refresh());
        }
        let f = match r {
            Ok(f) => Arc::unwrap_or_clone(f),
            Err(e) => {
                tasks.push(self.say(e));
                return Task::batch(tasks);
            }
        };
        if f.accounts.is_empty() && self.login.is_none() {
            self.login = Some(LoginPage::default());
        }
        (self.accounts, self.folders, self.counts, self.outbox) = (f.accounts, f.folders, f.counts, f.outbox);
        self.searches = f.searches;
        if f.turn == self.turn {
            (self.rows, self.saved, self.files.all, self.loaded) = (f.rows, f.saved, f.files, true);
            tasks.push(self.small_pictures());
            let here: HashSet<i64> = self.rows.iter().map(|r| r.thread).collect();
            self.chosen.retain(|t| here.contains(t));
            if f.limit == MANY && std::mem::take(&mut self.choosing_all) {
                self.chosen = here;
            }
            self.menu.take_if(|m| matches!(m, Menu::Row(t) if !self.rows.iter().any(|r| r.thread == *t)));
        }
        if let Some(l) = self.mailto.take_if(|l| is_file(l)) {
            tasks.push(self.open_link(&l));
        }
        if self.accounts.is_empty() {
            (self.open, self.writing) = (None, None);
        } else if let Some(l) = self.mailto.take() {
            tasks.push(self.write_to(&l));
        }
        if let Some(c) = &self.open {
            tasks.push(self.read(c.thread));
        }
        Task::batch(tasks)
    }

    // ── What is chosen ──────────────────────────────────────────────────

    fn choose_none(&mut self) {
        self.chosen.clear();
        self.choosing_all = false;
    }

    /// The conversations that a command is for: those that are marked,
    /// otherwise the one that is open or that the cursor is on.
    pub fn target(&self) -> Vec<i64> {
        if !self.chosen.is_empty() {
            return self.rows.iter().map(|r| r.thread).filter(|t| self.chosen.contains(t)).collect();
        }
        // What the keys are at among the files is a file, and not its message
        let cursor = self.cursor.filter(|_| !self.among_files());
        self.open.as_ref().map(|c| c.thread).or(cursor).into_iter().collect()
    }

    fn among_files(&self) -> bool {
        self.place == Place::Files && self.find.is_none()
    }

    /// The messages in a conversation that are in what is shown.
    fn messages_of(&self, threads: &[i64]) -> Vec<i64> {
        let mut v = vec![];
        for t in threads {
            if let Some(r) = self.rows.iter().find(|r| r.thread == *t) {
                v.extend(&r.messages);
            } else if let Some(c) = self.open.as_ref().filter(|c| c.thread == *t) {
                // Opened from a notification, or already gone from the list
                v.extend(c.letters.iter().filter(|l| l.m.role != Role::Sent).map(|l| l.m.id));
            }
        }
        v
    }

    fn accounts_of(&self, threads: &[i64]) -> HashSet<i64> {
        let open = self.open.iter().filter(|c| threads.contains(&c.thread)).flat_map(|c| c.letters.iter().map(|l| l.m.account));
        self.rows.iter().filter(|r| threads.contains(&r.thread)).map(|r| r.account).chain(open).collect()
    }

    /// Takes them out of the list at once, and goes on to the next.
    fn take_out(&mut self, threads: &[i64]) -> Task {
        let at = self.rows.iter().position(|r| threads.contains(&r.thread));
        self.rows.retain(|r| !threads.contains(&r.thread));
        self.choose_none();
        self.menu.take_if(|m| matches!(m, Menu::Row(t) if threads.contains(t)));
        let next = at.and_then(|i| self.rows.get(i).or(self.rows.last())).map(|r| r.thread);
        let was_open = self.open.as_ref().is_some_and(|c| threads.contains(&c.thread));
        if self.cursor.is_some_and(|c| threads.contains(&c)) || was_open {
            self.cursor = next;
        }
        if was_open {
            self.open = None;
            if let Some(n) = next.filter(|_| !self.narrow() && self.config.open_next) {
                return self.open_thread(n);
            }
        }
        Task::none()
    }

    pub fn move_to(&mut self, threads: &[i64], role: Role) -> Task {
        let words = match role {
            Role::Archive => tr("Arkiverat", "Archived"),
            Role::Trash => tr("Flyttat till papperskorgen", "Moved to the trash"),
            Role::Junk => tr("Flyttat till skräpposten", "Moved to spam"),
            _ => tr("Flyttat till inkorgen", "Moved to the inbox"),
        };
        self.moving(threads, words.into(), move |s, ids| s.move_to(ids, role, PATIENCE))
    }

    fn moving(
        &mut self,
        threads: &[i64],
        words: String,
        f: impl FnOnce(&store::Store, &[i64]) -> Result<Vec<(i64, Op)>, String> + Send + 'static,
    ) -> Task {
        let words = if threads.len() > 1 { format!("{words}: {}", mails(threads.len())) } else { words };
        self.moving_then(threads, f, move |result| Message::Moved { words, result })
    }

    fn moving_then(
        &mut self,
        threads: &[i64],
        f: impl FnOnce(&store::Store, &[i64]) -> Result<Vec<(i64, Op)>, String> + Send + 'static,
        then: impl FnOnce(Result<Vec<(i64, Op)>, String>) -> Message + Send + 'static,
    ) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        let ids = self.messages_of(threads);
        if ids.is_empty() {
            return Task::none();
        }
        let accounts = self.accounts_of(threads);
        let shown = self.take_out(threads);
        let work = blocking(
            move || {
                let r = f(&post.store, &ids);
                post.work(accounts);
                r
            },
            then,
        );
        Task::batch([shown, work])
    }

    pub fn mark(&mut self, threads: &[i64], star: bool, on: bool) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        let ids = self.messages_of(threads);
        let accounts = self.accounts_of(threads);
        for r in self.rows.iter_mut().filter(|r| threads.contains(&r.thread)) {
            if star { r.starred = on } else { r.unread = !on }
        }
        if let Some(c) = self.open.as_mut().filter(|c| threads.contains(&c.thread)) {
            for l in &mut c.letters {
                if star { l.m.flags.starred = on } else { l.m.flags.seen = on }
            }
        }
        self.write_down(move || {
            // One star is enough for a conversation, and it is the last one's
            let some = if star && on { &ids[ids.len().saturating_sub(1)..] } else { &ids[..] };
            post.store.mark(some, star, on)?;
            post.work(accounts);
            Ok(())
        })
    }

    /// Something short on the disk, after which the list is read again.
    pub fn write_down(&self, f: impl FnOnce() -> Result<(), String> + Send + 'static) -> Task {
        blocking(f, Message::Done)
    }

    /// Away from what is read or written, to something else. A draft is easy to
    /// find again: something was to be looked up for it, perhaps.
    fn leave(&mut self) -> Result<Task, Task> {
        let left = self.writing.is_some();
        let saved = self.put_away()?;
        if left {
            self.parked.clone_from(&self.left);
        }
        self.open = None;
        Ok(saved)
    }

    /// A conversation, and in it one letter.
    pub fn open_letter(&mut self, thread: i64, letter: i64) -> Task {
        Task::batch([self.open_at(thread, Some(letter)), crate::seek::to_hit()])
    }

    pub fn open_thread(&mut self, thread: i64) -> Task {
        self.open_at(thread, None)
    }

    /// As it stands in the list: at what was searched for.
    fn open_row(&mut self, thread: i64) -> Task {
        let hit = self.rows.iter().find(|r| r.thread == thread).and_then(|r| r.hit);
        let t = self.open_at(thread, hit);
        if hit.is_some() { Task::batch([t, crate::seek::to_hit()]) } else { t }
    }

    fn open_at(&mut self, thread: i64, letter: Option<i64>) -> Task {
        self.peek = false;
        self.menu = None;
        if self.open.as_ref().is_some_and(|c| c.thread == thread) && self.writing.is_none() {
            self.cursor = Some(thread);
            let Some((c, letter)) = self.open.as_mut().zip(letter) else { return Task::none() };
            c.look_at(letter);
            // It may be older than those that are here
            let here = c.earlier == 0 && !c.letters.is_empty() || c.letters.iter().any(|l| l.m.id == letter);
            return if here { Task::none() } else { self.read(thread) };
        }
        let saved = match self.leave() {
            Ok(t) => t,
            Err(t) => return t,
        };
        self.cursor = Some(thread);
        let mut c = Conversation::new(thread);
        if let Some(letter) = letter {
            c.look_at(letter);
        }
        self.open = Some(c);
        self.seek = None;
        self.panel.moved_on();
        let top = cosmic::iced::widget::operation::scroll_to(crate::reader::page_id(), AbsoluteOffset { x: 0.0, y: 0.0 });
        Task::batch([saved, self.read(thread), top, self.show_cursor(), unfocus()])
    }

    /// Scrolls so that the line of the cursor is seen.
    fn show_cursor(&self) -> Task {
        let height = view::row_height(self.config.dense);
        let Some(y) = self.cursor.and_then(|c| view::place_of(&self.rows, c, height)) else { return Task::none() };
        self.show_line(y, height)
    }

    pub fn show_line(&self, y: f32, height: f32) -> Task {
        let (top, seen, _) = self.scrolled;
        let to = if y < top {
            y
        } else if y + height > top + seen {
            y + height - seen
        } else {
            return Task::none();
        };
        cosmic::iced::widget::operation::scroll_to(list_id(), AbsoluteOffset { x: 0.0, y: to.max(0.0) })
    }

    fn step(&mut self, by: isize) -> Task {
        let at = self.cursor.and_then(|c| self.rows.iter().position(|r| r.thread == c));
        let to = match at {
            Some(i) => i.saturating_add_signed(by).min(self.rows.len().saturating_sub(1)),
            None => 0,
        };
        let Some(t) = self.rows.get(to).map(|r| r.thread) else { return Task::none() };
        if self.open.is_some() && self.writing.is_none() && Some(to) != at {
            return self.open_row(t);
        }
        self.cursor = Some(t);
        self.show_cursor()
    }

    fn step_draft(&mut self, by: isize) -> Task {
        let Some(last) = self.saved.len().checked_sub(1) else { return Task::none() };
        let at = self.draft_at.and_then(|id| self.saved.iter().position(|s| s.id == id));
        let to = at.map_or(0, |i| i.saturating_add_signed(by).min(last));
        self.draft_at = Some(self.saved[to].id);
        let above: f32 = self.saved[..to].iter().map(|s| view::saved_height(s) + 2.0).sum();
        self.show_line(above, view::saved_height(&self.saved[to]))
    }

    pub fn narrow(&self) -> bool {
        self.width < view::NARROW
    }

    /// The words that are read need the room more than the folders do.
    pub fn tight(&self) -> bool {
        self.width < view::TIGHT || (self.panel.open && self.width < view::WIDE)
    }

    pub fn side_shown(&self) -> bool {
        if self.tight() { self.peek } else { self.sidebar }
    }

    // ── Messages ────────────────────────────────────────────────────────

    #[allow(clippy::too_many_lines)]
    pub fn handle(&mut self, m: Message) -> Task {
        match m {
            Message::Nothing => Task::none(),
            Message::Ready(p, opened) => {
                let Some(post) = p.open() else { return Task::none() };
                self.locked = None;
                match post.store.accounts() {
                    Ok(all) => {
                        for a in all {
                            if let Some(c) = a.provider.client(&self.config) {
                                post.job(Job::Start(a, c));
                            }
                        }
                    }
                    Err(e) => self.locked = Some(e),
                }
                self.post = Some(post);
                let t = self.refresh();
                let words = match opened {
                    Opened::Whole => return t,
                    Opened::Locked => tr(
                        "Mejlen på disken gick inte att läsa med nyckeln i nyckelringen. De har lagts åt sidan och hämtas på nytt.",
                        "The mail on disk could not be read with the key in the keyring. It has been put aside and is fetched again.",
                    ),
                    Opened::Mended => tr(
                        "Mejlen på disken var skadade och hämtas på nytt. Konton, utkast, mallar och grupper är kvar så långt de gick att läsa. Det du har snoozat ligger i inkorgen igen, och tystade samtal hörs igen. Flyttar som inte hade nått servern får göras om.",
                        "The mail on disk was damaged and is fetched again. Accounts, drafts, templates and groups are kept as far as they could be read. What you snoozed is in the inbox again, and muted conversations are heard again. Moves that had not reached the server have to be made again.",
                    ),
                };
                Task::batch([t, self.toast(words.into(), None, 30)])
            }
            Message::Locked(e) => {
                self.locked = Some(e);
                Task::none()
            }
            Message::TryAgain => {
                self.locked = None;
                begin()
            }
            Message::Engine(e) => self.heard(e),
            Message::Added(Ok(id)) => {
                self.login = None;
                if matches!(&self.overlay, Some(Overlay::Dialog(d)) if matches!(**d, Dialog::Login)) {
                    self.overlay = None;
                }
                self.states.insert(id, State::Connecting);
                self.refresh()
            }
            Message::Added(Err(e)) => {
                if let Some(l) = &mut self.login {
                    l.failed(e);
                }
                Task::none()
            }
            Message::Removed(r) => {
                self.account = None;
                self.open = None;
                let t = self.turn_page();
                match r {
                    Ok(()) => t,
                    Err(e) => Task::batch([t, self.say(e)]),
                }
            }
            Message::Fresh(r) => self.fresh(r),
            Message::Read(t, r) => self.conversation_read(t, r),
            Message::Do(c) => self.run(c),
            Message::DoTo(c, t) => {
                self.menu = None;
                // Also for those that are marked, if it is one of them
                let all = if self.chosen.contains(&t) { self.target() } else { vec![t] };
                self.run_on(c, &all)
            }
            Message::Key(k, m, captured, text) => self.key(&k, m, captured, text.as_deref()),
            Message::Go(p) => self.go(p),
            Message::Account(a) => {
                self.account = a;
                if matches!(self.place, Place::Mail(View::Folder(_)) | Place::Outbox | Place::Drafts) {
                    self.place = INBOX;
                }
                self.turn_page()
            }
            Message::Fold(a) => {
                if !self.folded.remove(&a) {
                    self.folded.insert(a);
                }
                Task::none()
            }
            Message::Tab(c) => {
                self.tab = c;
                self.turn_page()
            }
            Message::OnlyUnread(on) => {
                self.only_unread = on;
                self.turn_page()
            }
            Message::Open(t) if self.held.shift() => {
                // All from the one that was touched last
                let at = |t: i64| self.rows.iter().position(|r| r.thread == t);
                let Some(end) = at(t) else { return Task::none() };
                let start = self.cursor.and_then(at).unwrap_or(end);
                let some: Vec<i64> = self.rows[start.min(end)..=start.max(end)].iter().map(|r| r.thread).collect();
                self.chosen.extend(some);
                Task::none()
            }
            Message::Open(t) if self.held.control() => self.handle(Message::Choose(t)),
            Message::Open(t) => self.open_row(t),
            Message::Drag(t) => {
                self.menu = None;
                self.dragged = if self.chosen.contains(&t) { self.target() } else { vec![t] };
                Task::none()
            }
            Message::DragOver(s, on) => {
                if on {
                    self.over = (!self.dragged.is_empty()).then_some(s);
                } else if self.over == Some(s) {
                    self.over = None;
                }
                Task::none()
            }
            Message::DragEnd => {
                // Nobody tells what the pointer has left meanwhile
                (self.over, self.hover) = (None, None);
                Task::none()
            }
            Message::DropOn(s) => {
                (self.over, self.hover) = (None, None);
                let all = std::mem::take(&mut self.dragged);
                self.dropped(s, &all)
            }
            Message::Held(m) => {
                self.held = m;
                Task::none()
            }
            Message::Choose(t) => {
                self.choosing_all = false;
                self.menu = None;
                if !self.chosen.remove(&t) {
                    self.chosen.insert(t);
                }
                self.cursor = Some(t);
                Task::none()
            }
            Message::Empty => {
                let Some(post) = self.post.clone() else { return Task::none() };
                let all = self.folders_here();
                let more: Vec<_> = all.iter().copied().filter(|(_, f)| post.store.floor(*f).is_ok_and(|n| n != 1)).collect();
                let left: Vec<i64> = more.iter().map(|(_, f)| *f).collect();
                let waits = !left.is_empty();
                let words = tr("Hämtar resten av mappen …", "Fetching the rest of the folder …");
                let shown = if waits { self.toast(words.into(), None, 45) } else { Task::none() };
                let toast = self.toast.as_ref().filter(|_| waits).map_or(0, |t| t.id);
                self.emptying = Some(Emptying { toast, place: self.place, all, left });
                if !waits {
                    return self.handle(Message::EmptyNow(toast));
                }
                for (a, f) in more {
                    post.job(Job::Tell(a, Command::Whole(f)));
                }
                let long = future(async move {
                    tokio::time::sleep(Duration::from_secs(45)).await;
                    Message::EmptyNow(toast)
                });
                Task::batch([shown, long])
            }
            Message::EmptyNow(turn) => {
                let (Some(e), Some(post)) = (self.emptying.take_if(|e| e.toast == turn), self.post.clone()) else { return Task::none() };
                self.toast.take_if(|t| t.id == turn);
                if e.place != self.place || e.all != self.folders_here() || self.find.is_some() || self.overlay.is_some() {
                    return Task::none();
                }
                // Also those that are not in the list yet, or not shown
                let filter = Filter { unread: false, limit: MANY, ..self.filter() };
                let folders = self.folders_here();
                let find = move || {
                    let rows = post.store.list(&filter)?;
                    let more = rows.len() == MANY || folders.iter().any(|(_, f)| post.store.floor(*f).is_ok_and(|n| n != 1));
                    Ok((rows.iter().map(|r| r.thread).collect(), rows.into_iter().flat_map(|r| r.messages).collect(), more))
                };
                blocking(find, Message::Emptying)
            }
            Message::Emptying(Ok((threads, ..))) if threads.is_empty() => Task::none(),
            Message::Emptying(Ok((threads, ids, more))) => self.ask(Dialog::DeleteForever(threads, ids, more)),
            Message::Emptying(Err(e)) => self.say(e),
            Message::ChooseNone => {
                self.choose_none();
                Task::none()
            }
            Message::Hover(t, on) => {
                if on {
                    self.hover = Some(t);
                } else if self.hover == Some(t) {
                    self.hover = None;
                }
                Task::none()
            }
            Message::Scrolled(y, seen, all) => {
                self.scrolled = (y, seen, all);
                // Near the end, and there may be more
                let n = self.rows.len().max(self.files.all.len());
                if n >= self.limit && all - y - seen < 600.0 {
                    self.limit += PAGE;
                    return self.refresh();
                }
                if n < self.limit && all - y - seen < 40.0 && self.find.is_none() {
                    self.fetch_older();
                }
                Task::none()
            }
            Message::OpenSaved(id) => {
                // What is open is newer than what is in the list
                if self.writing.as_ref().is_some_and(|w| w.is_kept_as(id)) {
                    return Task::none();
                }
                let Some(s) = self.saved.iter().find(|s| s.id == id).cloned() else { return Task::none() };
                if s.elsewhere { self.go_on(s.id, s.account) } else { self.edit(s.account, s.draft, Some(s.id)) }
            }
            Message::DropSaved(id) => {
                let Some(i) = self.saved.iter().position(|s| s.id == id) else { return Task::none() };
                let s = self.saved.remove(i);
                self.discard((!s.elsewhere).then_some(id), s.account, s.draft, s.elsewhere.then_some(id))
            }
            Message::TakeBack(id) => self.take_back(id),
            Message::SendNow(id) => {
                let Some(post) = self.post.clone() else { return Task::none() };
                let account = self.outbox.iter().find(|o| o.id == id).map(|o| o.account);
                self.write_down(move || {
                    post.store.send_again(id, when::now())?;
                    post.work(account);
                    Ok(())
                })
            }
            Message::Find(text) => {
                self.menu = None;
                if text.trim().is_empty() && self.find.is_none() {
                    return Task::none();
                }
                // What is found is to be seen
                let away = if self.narrow() && (self.open.is_some() || self.writing.is_some() || self.panel.open) {
                    match self.leave() {
                        Ok(t) => {
                            self.panel.open = false;
                            t
                        }
                        Err(t) => return t,
                    }
                } else {
                    Task::none()
                };
                let begun = kuvert_core::query::begun(&text).map(str::to_string);
                self.find = Some(Find { text: text.clone(), busy: 0, asked: false, trouble: None, people: vec![] });
                let t = Task::batch([away, self.turn_page()]);
                let (Some(name), Some(post)) = (begun, self.post.clone()) else { return t };
                let find = move || post.store.people(&name, 2).unwrap_or_default();
                Task::batch([t, blocking(find, move |v| Message::FindPeople(text, v))])
            }
            Message::FindWith(text) => {
                Task::batch([self.handle(Message::Find(text)), text_input::focus(find_id()), text_input::move_cursor_to_end(find_id())])
            }
            Message::FindPeople(text, v) => {
                if let Some(f) = self.find.as_mut().filter(|f| f.text == text) {
                    f.people = v;
                }
                Task::none()
            }
            Message::Resume => {
                let (Some(Left { id, at, .. }), Some(post)) = (self.parked.take(), &self.post) else { return Task::none() };
                match post.store.drafts().map(|v| v.into_iter().find(|s| s.id == id && !s.elsewhere)) {
                    Ok(Some(s)) => {
                        let t = self.edit(s.account, s.draft, Some(id));
                        if let Some(w) = &mut self.writing {
                            w.go_to(at);
                        }
                        t
                    }
                    Ok(None) => self.say(tr("Utkastet finns inte kvar.", "The draft is not there any longer.")),
                    Err(e) => self.say(e),
                }
            }
            Message::Unpark => {
                self.parked = None;
                Task::none()
            }
            Message::Seek(m) => self.seek_update(m),
            Message::Files(m) => self.files_update(m),
            Message::Who(a) => {
                let Some(post) = self.post.clone() else { return Task::none() };
                blocking(move || Box::new(post.store.person(&a, 4)), Message::Person)
            }
            Message::Loose(r) => self.loose_read(r),
            Message::Person(r) => match *r {
                Ok(p) => self.ask(Dialog::Person(Box::new(p))),
                Err(e) => self.say(e),
            },
            Message::GoTo(thread) => {
                self.overlay = None;
                self.open_thread(thread)
            }
            Message::KeepSearch => {
                let Some(f) = &self.find else { return Task::none() };
                let name = f.text.trim().chars().take(40).collect();
                self.ask(Dialog::Search(name))
            }
            Message::DropSearch(id) => {
                let (Some(s), Some(post)) = (self.searches.iter().find(|s| s.id == id).cloned(), &self.post) else { return Task::none() };
                if let Err(e) = post.store.drop_search(id) {
                    return self.say(e);
                }
                let t = self.refresh();
                let said = self.toast(tr("Sökningen är borttagen", "The search is removed").into(), Some(Undo::Search(s.name, s.body)), 6);
                Task::batch([t, said])
            }
            Message::FindSubmit => {
                let Some(post) = &self.post else { return Task::none() };
                let accounts: Vec<i64> = self.accounts.iter().map(|a| a.id).filter(|a| self.account.is_none_or(|x| x == *a)).collect();
                let Some(f) = self.find.as_mut().filter(|f| !f.text.trim().is_empty()) else { return Task::none() };
                f.asked = true;
                f.busy = accounts.len();
                f.trouble = None;
                for a in accounts {
                    post.job(Job::Tell(a, Command::Search(Box::new(Query::parse(&f.text)))));
                }
                unfocus()
            }
            Message::FindClose => {
                if self.find.take().is_none() {
                    return unfocus();
                }
                Task::batch([self.turn_page(), unfocus()])
            }
            Message::Tidied(words, result) => {
                let t = self.refresh();
                let said = match result {
                    Ok(d) => self.toast(words, Some(Undo::Tidied(d)), PATIENCE as u64),
                    Err(e) => self.say(e),
                };
                Task::batch([t, said])
            }
            Message::Moved { words, result } => {
                let t = self.refresh();
                let said = match result {
                    Ok(undo) if undo.is_empty() => Task::none(),
                    Ok(undo) => self.toast(words, Some(Undo::Move(undo)), PATIENCE as u64),
                    Err(e) => self.say(e),
                };
                Task::batch([t, said])
            }
            Message::Ruled(words, undo) => {
                let t = self.refresh();
                Task::batch([t, self.toast(words, Some(undo), 8)])
            }
            Message::Done(r) => {
                let t = self.refresh();
                match r {
                    Ok(()) => t,
                    Err(e) => Task::batch([t, self.say(e)]),
                }
            }
            Message::Menu(m) if m == Some(Menu::Templates) => {
                self.look_up();
                self.menu = m;
                Task::none()
            }
            Message::Menu(m) => {
                self.menu = if self.menu == m { None } else { m };
                Task::none()
            }
            Message::SnoozeUntil(t) => {
                self.menu = None;
                self.overlay = None;
                let threads = self.target();
                self.snooze(&threads, t)
            }
            Message::MoveInto(folder) => {
                self.menu = None;
                let always = match self.overlay.take() {
                    Some(Overlay::Dialog(d)) => match *d {
                        Dialog::Folders(_, a) => a,
                        _ => None,
                    },
                    _ => None,
                };
                let threads = self.target();
                let name = self.folders.iter().find(|f| f.id == folder).map(|f| f.words().to_string()).unwrap_or_default();
                let words = if sv() { format!("Flyttat till {name}") } else { format!("Moved to {name}") };
                // In the inbox is where all goes without a rule
                let inbox = self.folders.iter().any(|f| f.id == folder && f.role == Role::Inbox);
                let now = always.as_ref().and_then(|a| (a.on && !inbox).then_some(folder));
                let Some(Always { account, email, was, .. }) = always.filter(|a| a.was != now) else {
                    return self.moving(&threads, words, move |s, ids| s.move_to_folder(ids, folder, PATIENCE));
                };
                let words = match (now.is_some(), sv()) {
                    (true, true) => format!("{words}. Dit går nu allt från {email}"),
                    (true, false) => format!("{words}. All from {email} goes there now"),
                    (false, true) => format!("{words}. Det från {email} stannar nu i inkorgen"),
                    (false, false) => format!("{words}. What comes from {email} stays in the inbox now"),
                };
                let who = email.clone();
                let work = move |s: &store::Store, ids: &[i64]| {
                    let v = s.move_to_folder(ids, folder, PATIENCE)?;
                    s.set_rule(account, &who, now)?;
                    Ok(v)
                };
                let done = move |r: Result<_, String>| match r {
                    Ok(v) => Message::Ruled(words, Undo::Rule(account, email, was, v)),
                    Err(e) => Message::Moved { words, result: Err(e) },
                };
                self.moving_then(&threads, work, done)
            }
            Message::Teach(k) => {
                self.menu = None;
                let from =
                    self.open.as_ref().and_then(|c| c.letters.iter().rev().find(|l| l.m.role != Role::Sent)).map(|l| l.m.head.from.clone());
                let (Some(from), Some(post)) = (from, self.post.clone()) else { return Task::none() };
                let words = if sv() {
                    format!("Mejl från {} hamnar nu under {}", from.short(), k.words())
                } else {
                    format!("Mail from {} now goes to {}", from.short(), k.words())
                };
                Task::batch([self.write_down(move || post.store.teach(&from.email, k)), self.say(words)])
            }
            Message::Block(email, threads) => {
                self.menu = None;
                let Some(post) = self.post.clone() else { return Task::none() };
                let ids = self.messages_of(&threads);
                let accounts = self.accounts_of(&threads);
                let shown = self.take_out(&threads);
                let who = email.clone();
                let work = move || {
                    let r = post.store.block_sender(&who, &ids, PATIENCE)?;
                    post.work(accounts);
                    Ok(r)
                };
                Task::batch([shown, blocking(work, move |r| Message::Blocked(email, r))])
            }
            Message::Blocked(email, r) => {
                let (block, moves) = match r {
                    Ok(v) => v,
                    Err(e) => return Task::batch([self.refresh(), self.say(e)]),
                };
                if !block {
                    let words = if sv() {
                        format!("Mejlet kommer inte från {email}, så adressen blockeras inte. Det är flyttat till skräpposten.")
                    } else {
                        format!("The message is not from {email}, so the address is not blocked. It has been moved to the spam.")
                    };
                    let t = self.refresh();
                    return Task::batch([t, self.toast(words, Some(Undo::Move(moves)), 10)]);
                }
                let words = if sv() {
                    format!("{email} är blockerad. Det som kommer därifrån hamnar i skräpposten.")
                } else {
                    format!("{email} is blocked. What comes from there goes to the spam.")
                };
                let t = self.refresh();
                Task::batch([t, self.toast(words, Some(Undo::Block(email, moves)), 8)])
            }
            Message::Discarded(account, r) => {
                let t = self.refresh();
                let said = match r {
                    Ok((d, moves)) => {
                        self.toast(tr("Utkastet är kastat", "The draft is discarded").into(), Some(Undo::Discard(account, d, moves)), 8)
                    }
                    Err(e) => self.say(e),
                };
                Task::batch([t, said])
            }
            Message::Muted(ids, r) => {
                let moves = match r {
                    Ok(v) => v,
                    Err(e) => return Task::batch([self.refresh(), self.say(e)]),
                };
                let words = tr("Tystat: det som kommer till samtalet går till arkivet", "Muted: what comes to it goes to the archive");
                let t = self.refresh();
                Task::batch([t, self.toast(words.into(), Some(Undo::Mute(ids, moves)), 6)])
            }
            Message::HideToast(id) => {
                self.toast = self.toast.take().filter(|t| t.id != id);
                Task::none()
            }
            Message::UndoToast => self.undo(),
            Message::Tick => self.tick(),
            Message::New(all) => self.tell_of(&all),
            Message::Show(token) => self.show(token),
            Message::Pressed(thread, token) => Task::batch([self.show(token), self.open_thread(thread)]),
            Message::Handled(account, id, archive) => {
                let Some(post) = self.post.clone() else { return Task::none() };
                self.write_down(move || {
                    // It may have been moved since it was told of
                    let here = post.store.message(id)?.is_some_and(|m| m.role == Role::Inbox);
                    let r = post
                        .store
                        .mark(&[id], false, true)
                        .and_then(|()| if archive && here { post.store.move_to(&[id], Role::Archive, 0).map(|_| ()) } else { Ok(()) });
                    post.work([account]);
                    r
                })
            }
            Message::Focused(on) => {
                self.focused = on;
                self.held = keyboard::Modifiers::empty();
                Task::none()
            }
            Message::Reader(m) => self.reader_update(m),
            Message::Write(m) => self.write_update(m),
            Message::Panel(m) => self.panel_update(m),
            Message::Palette(m) => self.palette_update(m),
            Message::Dialog(m) => self.dialog_update(m),
            Message::Login(m) => self.login_update(m),
            Message::Close => self.close(),
            Message::Leave(id) if self.core.main_window_id() == Some(id) => self.close(),
            Message::Leave(_) => Task::none(),
            Message::Closed(id) => {
                if self.core.main_window_id() == Some(id) {
                    self.core.set_main_window_id(None);
                }
                Task::none()
            }
            Message::QuitNow => cosmic::iced::exit(),
        }
    }

    fn heard(&mut self, e: Event) -> Task {
        match e {
            Event::State(a, s) => {
                self.states.insert(a, s);
                Task::none()
            }
            Event::Changed => self.refresh(),
            Event::New(ids) => {
                let Some(post) = self.post.clone().filter(|_| self.config.notify) else { return Task::none() };
                let some = self.config.notify_dear;
                let read = move || {
                    let told = |id: &&i64| !some || post.store.place_of(**id).is_ok_and(|p| p.1);
                    ids.iter().filter(told).filter_map(|i| Some(said(&post.store, post.store.message(*i).ok()??))).collect()
                };
                blocking(read, Message::New)
            }
            Event::Body(id) if self.going_on == Some(id) => {
                let account = self.saved.iter().find(|s| s.elsewhere && s.id == id).map(|s| s.account);
                self.going_on = None;
                if self.writing.is_some() || self.place != Place::Drafts {
                    // Not over what the user does now
                    return self.say(tr("Utkastet är hämtat och går att öppna.", "The draft has come, and can be opened."));
                }
                account.map_or_else(Task::none, |a| self.go_on(id, a))
            }
            Event::Body(id) => match &self.open {
                Some(c) if c.letters.iter().any(|l| l.m.id == id) => self.read(c.thread),
                _ => Task::none(),
            },
            Event::NoBody(id, e) => {
                if self.going_on == Some(id) {
                    self.going_on = None;
                    return self.say(e);
                }
                if let Some(l) = self.open.as_mut().and_then(|c| c.letters.iter_mut().find(|l| l.m.id == id)) {
                    l.trouble = Some(e);
                }
                Task::none()
            }
            Event::Kept(id) => {
                if let Some(left) = &mut self.quitting {
                    left.retain(|l| *l != -id);
                    if left.is_empty() {
                        return cosmic::iced::exit();
                    }
                }
                Task::none()
            }
            Event::Sent(id) => {
                if let Some(left) = &mut self.quitting {
                    left.retain(|l| *l != id);
                    if left.is_empty() {
                        return cosmic::iced::exit();
                    }
                }
                let t = self.refresh();
                Task::batch([t, self.say(tr("Skickat", "Sent"))])
            }
            Event::NoSmtp(a) => {
                self.no_smtp.insert(a);
                let Some(email) = self.account_of(a).map(|a| a.email.clone()).filter(|e| !self.config.no_smtp.contains(e)) else {
                    return Task::none();
                };
                self.config.no_smtp.push(email);
                self.save_config()
            }
            Event::NotSent(_, e) => {
                self.quitting = None;
                let t = self.refresh();
                let words = tr("Mejlet skickades inte och ligger i utkorgen.", "The message was not sent, and is in the outbox.");
                Task::batch([t, self.toast(format!("{words} {e}"), None, 12)])
            }
            Event::Whole(folder) => {
                let Some(e) = &mut self.emptying else { return Task::none() };
                e.left.retain(|f| *f != folder);
                let turn = e.toast;
                if e.left.is_empty() { self.handle(Message::EmptyNow(turn)) } else { Task::none() }
            }
            Event::Searched(_, r) => {
                if let Some(f) = &mut self.find {
                    f.busy = f.busy.saturating_sub(1);
                    if let Err(e) = r {
                        f.trouble = Some(e);
                    }
                }
                self.refresh()
            }
            Event::Refused(e) => {
                let t = self.refresh();
                Task::batch([t, self.toast(e, None, 10)])
            }
        }
    }

    /// New mail, for the desktop to show. Newsletters can wait.
    fn tell_of(&mut self, all: &[(store::Message, String)]) -> Task {
        if self.focused && self.place == INBOX || !self.config.notify {
            return Task::none();
        }
        if all.len() > 3 {
            let from: Vec<&str> = all.iter().take(4).map(|(m, _)| m.head.from.short()).collect();
            let title = if sv() { format!("{} nya mejl", all.len()) } else { format!("{} new messages", all.len()) };
            return notify_of(all[0].0.thread, None, title, from.join(", "));
        }
        Task::batch(all.iter().map(|(m, said)| {
            // One of the user's own, that nobody has answered
            let who = match m.head.to.first() {
                Some(a) if m.role == Role::Sent && sv() => format!("Inget svar från {}", a.short()),
                Some(a) if m.role == Role::Sent => format!("No answer from {}", a.short()),
                _ => m.head.from.short().to_string(),
            };
            notify_of(
                m.thread,
                (m.role == Role::Inbox).then_some((m.account, m.id)),
                who,
                format!("{}\n{said}", m.head.title()).trim_end().into(),
            )
        }))
    }

    fn tick(&mut self) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        // One clock stands still while the computer sleeps. The connections
        // are dead then, though nobody has said so
        let (then, start) = std::mem::replace(&mut self.clocks, (when::now(), std::time::Instant::now()));
        let slept = self.clocks.0 - then - i64::try_from(start.elapsed().as_secs()).unwrap_or(0);
        if slept > 45 {
            post.job(Job::All(Command::Sync));
        }
        if self.counts.snoozed == 0 {
            return Task::none();
        }
        blocking(
            move || {
                let woken = post.store.wake(when::now()).unwrap_or_default();
                woken.iter().filter_map(|i| Some((post.store.message(*i).ok()??, String::new()))).collect::<Vec<_>>()
            },
            // Asked for by the user, so it is told of whoever it is from
            |v| if v.is_empty() { Message::Nothing } else { Message::New(v) },
        )
        .chain(message(Message::Engine(Event::Changed)))
    }

    fn undo(&mut self) -> Task {
        let Some(u) = self.toast.take().and_then(|t| t.undo) else { return Task::none() };
        match u {
            Undo::Move(v) => {
                self.thrown_back(&v);
                let Some(post) = self.post.clone() else { return Task::none() };
                let accounts: Vec<i64> = self.accounts.iter().map(|a| a.id).collect();
                self.write_down(move || {
                    post.store.undo(&v)?;
                    post.work(accounts);
                    Ok(())
                })
            }
            Undo::Snooze(ids) => {
                let Some(post) = self.post.clone() else { return Task::none() };
                self.write_down(move || post.store.snooze(&ids, None))
            }
            Undo::Block(email, moves) => {
                let Some(post) = self.post.clone() else { return Task::none() };
                let accounts: Vec<i64> = self.accounts.iter().map(|a| a.id).collect();
                self.write_down(move || {
                    post.store.block(&email, false)?;
                    post.store.undo(&moves)?;
                    post.work(accounts);
                    Ok(())
                })
            }
            Undo::OnlyLast(email, moves) => {
                let Some(post) = self.post.clone() else { return Task::none() };
                let accounts: Vec<i64> = self.accounts.iter().map(|a| a.id).collect();
                self.only_last_shown(&email, false);
                self.write_down(move || {
                    post.store.keep_only_last(&email, false)?;
                    post.store.undo(&moves)?;
                    post.work(accounts);
                    Ok(())
                })
            }
            Undo::Rule(account, email, was, moves) => {
                let Some(post) = self.post.clone() else { return Task::none() };
                self.write_down(move || {
                    post.store.set_rule(account, &email, was)?;
                    post.store.undo(&moves)?;
                    post.work([account]);
                    Ok(())
                })
            }
            Undo::Learn(word) => self.unlearn(&word),
            Undo::Search(name, query) => self.keep_search(&name, &query),
            Undo::Mute(ids, moves) => {
                let Some(post) = self.post.clone() else { return Task::none() };
                let accounts: Vec<i64> = self.accounts.iter().map(|a| a.id).collect();
                self.write_down(move || {
                    post.store.mute(&ids, false)?;
                    post.store.undo(&moves)?;
                    post.work(accounts);
                    Ok(())
                })
            }
            Undo::Discard(account, draft, moves) => {
                let Some(post) = self.post.clone() else { return Task::none() };
                self.write_down(move || {
                    if let Some(d) = draft {
                        post.store.save_draft(None, account, &d)?;
                    }
                    post.store.undo(&moves)?;
                    post.work([account]);
                    Ok(())
                })
            }
            Undo::Tidied(d) => {
                let Some(post) = self.post.clone() else { return Task::none() };
                let accounts: Vec<i64> = self.accounts.iter().map(|a| a.id).collect();
                self.write_down(move || {
                    post.store.mark(&d.starred, true, false)?;
                    post.store.mark(&d.read, false, false)?;
                    post.store.snooze(&d.snoozed, None)?;
                    post.store.undo(&d.moved)?;
                    post.work(accounts);
                    Ok(())
                })
            }
            Undo::Send(id, moves) => {
                let t = self.take_back(id);
                let (false, Some(post)) = (moves.is_empty(), self.post.clone()) else { return t };
                let accounts: Vec<i64> = self.accounts.iter().map(|a| a.id).collect();
                let back = self.write_down(move || {
                    post.store.undo(&moves)?;
                    post.work(accounts);
                    Ok(())
                });
                Task::batch([t, back])
            }
            Undo::Draft(which, subject, text) => {
                // Not into another that has been opened since
                if let Some(w) = self.writing.as_mut().filter(|w| w.id == which) {
                    w.draft.subject = subject;
                    w.set_text(&text);
                    return self.changed();
                }
                Task::none()
            }
        }
    }

    fn snooze(&mut self, threads: &[i64], until: i64) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        let ids = self.messages_of(threads);
        if ids.is_empty() {
            return Task::none();
        }
        let words = if sv() { format!("Kommer tillbaka {}", when::long(until)) } else { format!("Comes back {}", when::long(until)) };
        let shown = self.take_out(threads);
        let back = ids.clone();
        let t = self.write_down(move || post.store.snooze(&ids, Some(until)));
        Task::batch([shown, t, self.toast(words, Some(Undo::Snooze(back)), 6)])
    }

    /// What has not left yet comes back as a draft.
    fn take_back(&mut self, id: i64) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        // The one that is open first: else there is no place for that one
        let saved = match self.put_away() {
            Ok(t) => t,
            Err(t) => return t,
        };
        match post.store.unsend(id) {
            Ok(Some(o)) => {
                let t = Task::batch([saved, self.edit(o.account, o.draft, None)]);
                // It is nowhere else now, so it is a draft from the start
                if let Some(w) = &mut self.writing {
                    w.touched();
                }
                Task::batch([t, self.save_now(), self.refresh()])
            }
            Ok(None) => Task::batch([saved, self.say(tr("Det hann skickas.", "It had already been sent."))]),
            Err(e) => Task::batch([saved, self.say(e)]),
        }
    }

    /// The accounts and the folders of what is shown.
    fn folders_here(&self) -> Vec<(i64, i64)> {
        match self.place {
            Place::Mail(View::Role(r)) => {
                let mine = |f: &&Folder| f.role == r && self.account.is_none_or(|a| a == f.account);
                self.folders.iter().filter(mine).map(|f| (f.account, f.id)).collect()
            }
            Place::Mail(View::Folder(id)) => self.folders.iter().filter(|f| f.id == id).map(|f| (f.account, f.id)).collect(),
            _ => vec![],
        }
    }

    fn fetch_older(&mut self) {
        let Some(post) = &self.post else { return };
        for (a, f) in self.folders_here() {
            post.job(Job::Tell(a, Command::Older(f)));
        }
    }

    pub fn go(&mut self, p: Place) -> Task {
        let saved = match self.put_away() {
            Ok(t) => t,
            Err(t) => return t,
        };
        self.place = p;
        self.peek = false;
        self.find = None;
        self.open = None;
        self.cursor = None;
        self.only_unread = false;
        self.panel.moved_on();
        self.files.all_again();
        if let (Some(post), Place::Mail(v)) = (&self.post, p) {
            for f in &self.folders {
                if matches!(v, View::Folder(id) if id == f.id) || matches!(v, View::Role(r) if r == f.role && r != Role::Inbox) {
                    post.job(Job::Tell(f.account, Command::Folder(f.id)));
                }
            }
        }
        if matches!(p, Place::Mail(View::Folder(_))) {
            self.account = None;
        }
        Task::batch([saved, self.turn_page()])
    }

    pub fn keep_search(&mut self, name: &str, query: &str) -> Task {
        let Some(post) = &self.post else { return Task::none() };
        match post.store.save_search(name, query) {
            Ok(()) => self.refresh(),
            Err(e) => self.say(e),
        }
    }

    /// The window goes away, but the mail goes on coming if the user wants.
    fn close(&mut self) -> Task {
        // Without mail to look after there is nothing to go on with
        if !self.config.background || self.accounts.is_empty() || self.quitting.is_some() {
            return self.quit();
        }
        let Some(id) = self.core.main_window_id() else { return Task::none() };
        let saved = match self.put_away() {
            Ok(t) => t,
            Err(t) => return t,
        };
        (self.open, self.overlay, self.menu, self.focused) = (None, None, None, false);
        let mut all = vec![saved, window::close(id)];
        if !self.config.background_told {
            self.config.background_told = true;
            all.push(self.save_config());
            let words = tr(
                "Mejl hämtas och skickas även när fönstret är stängt. Ctrl+Q avslutar helt, och det går att stänga av i inställningarna.",
                "Mail is fetched and sent though the window is closed. Ctrl+Q ends it all, and it can be turned off in the settings.",
            );
            all.push(future(async move {
                match notify::show(tr("Kuvert fortsätter i bakgrunden", "Kuvert goes on in the background").into(), words.into(), vec![])
                    .await
                {
                    Some(notify::Pressed::Open(token)) => Message::Show(token),
                    _ => Message::Nothing,
                }
            }));
        }
        Task::batch(all)
    }

    /// The window comes forward, or comes back.
    fn show(&mut self, token: Option<String>) -> Task {
        if self.core.main_window_id().is_some() {
            return match token {
                Some(t) => cosmic::task::message(cosmic::Action::Cosmic(cosmic::app::Action::Activate(t))),
                None => Task::none(),
            };
        }
        let mut s = window::Settings {
            size: SIZE.into(),
            min_size: Some(LEAST.into()),
            resizable: true,
            resize_border: 8,
            decorations: false,
            transparent: true,
            exit_on_close_request: false,
            ..window::Settings::default()
        };
        s.platform_specific.application_id = <Self as Application>::APP_ID.into();
        let (id, open) = window::open(s);
        self.core.set_main_window_id(Some(id));
        self.focused = true;
        let forward = match token {
            Some(t) => cosmic::task::message(cosmic::Action::Cosmic(cosmic::app::Action::Activate(t))),
            None => Task::none(),
        };
        Task::batch([open.discard().chain(forward), self.refresh()])
    }

    fn kept_or_told(&mut self) -> Result<(), Task> {
        match self.keep() {
            Err(e) if !std::mem::replace(&mut self.would_lose, true) => Err(self.say(format!(
                "{} {e}",
                tr(
                    "Utkastet kunde inte sparas. Avsluta en gång till för att göra det ändå.",
                    "The draft could not be saved. Quit again to do so all the same."
                )
            ))),
            _ => Ok(()),
        }
    }

    fn quit(&mut self) -> Task {
        if self.quitting.is_some() {
            return cosmic::iced::exit();
        }
        // The first time it is only told that it would be lost
        if let Err(t) = self.kept_or_told() {
            return t;
        }
        let draft = self.writing.as_ref().and_then(|w| w.saved_as());
        let Some(post) = self.post.clone() else { return cosmic::iced::exit() };
        // What is only waiting for a change of mind goes now
        let now = when::now();
        let soon: Vec<(i64, i64)> = post
            .store
            .outbox()
            .unwrap_or_default()
            .iter()
            .filter(|o| o.error.is_none() && o.send_at <= now + 60)
            .map(|o| (o.id, o.account))
            .collect();
        // The draft can be gone on with elsewhere, if there is a connection
        let draft = draft.filter(|(id, a)| {
            matches!(self.states.get(a), Some(State::Online | State::Busy)) && post.store.put_down(*id).unwrap_or_default()
        });
        if soon.is_empty() && draft.is_none() {
            return cosmic::iced::exit();
        }
        self.quitting = Some(soon.iter().map(|(id, _)| *id).chain(draft.map(|(id, _)| -id)).collect());
        let (words, patience) = if soon.is_empty() {
            (tr("Sparar utkastet på servern innan Kuvert stängs …", "Saving the draft on the server before Kuvert closes …"), 6)
        } else {
            (tr("Skickar mejlet innan Kuvert stängs …", "Sending the message before Kuvert closes …"), 20)
        };
        for (id, _) in &soon {
            let _ = post.store.send_again(*id, now);
        }
        post.work(soon.into_iter().chain(draft).map(|(_, a)| a));
        let id = self.id();
        self.toast = Some(Toast { id, text: words.into(), undo: None });
        future(async move {
            tokio::time::sleep(Duration::from_secs(patience)).await;
            Message::QuitNow
        })
    }

    // ── Keys and commands ───────────────────────────────────────────────

    fn key(&mut self, key: &Key, m: Modifiers, captured: bool, text: Option<&str>) -> Task {
        let g = std::mem::take(&mut self.after_g);
        if let Key::Named(n) = key {
            match n {
                Named::Escape => return self.escape(),
                Named::Enter if m.control() && self.writing.is_some() && self.overlay.is_none() => {
                    return self.write_update(if m.shift() { WriteMessage::SendArchive } else { WriteMessage::Send(None) });
                }
                _ => {}
            }
        }
        // The way out is open whatever is in front
        if Cmd::from_key(key, m) == Some(Cmd::Quit) {
            return self.run(Cmd::Quit);
        }
        if captured || self.accounts.is_empty() {
            return Task::none();
        }
        if let Some(o) = &self.overlay {
            return match (o, key) {
                (Overlay::Palette(_), Key::Named(n)) => self.palette_key(*n),
                (Overlay::Dialog(_), Key::Named(Named::Enter)) => self.dialog_update(DialogMessage::Submit),
                _ => Task::none(),
            };
        }
        if self.writing.is_some()
            && let Some(m) = crate::write::key(key, m)
        {
            return self.write_update(m);
        }
        if let Some(c) = Cmd::from_key(key, m) {
            // What is behind the draft is not what is meant
            return if self.writing.is_some() && c.is_for_mail() { Task::none() } else { self.run(c) };
        }
        // A draft that is being written is not a list
        if self.writing.is_some() {
            return Task::none();
        }
        // A little of what was seen is seen still
        let page = (self.height - 220.0).max(120.0);
        let turn = |by: f32| {
            let by = AbsoluteOffset { x: 0.0, y: by };
            let id = if self.open.is_some() { crate::reader::page_id() } else { list_id() };
            cosmic::iced::widget::operation::scroll_by(id, by)
        };
        if matches!(key, Key::Character(c) if c == " ") && self.open.is_some() && !m.control() {
            return turn(if m.shift() { -page } else { page });
        }
        if let Key::Named(n) = key {
            return match n {
                Named::PageDown => turn(page),
                Named::PageUp => turn(-page),
                Named::Home => turn(-1e6),
                Named::End => turn(1e6),
                Named::ArrowDown => self.run(Cmd::Next),
                Named::ArrowUp => self.run(Cmd::Previous),
                Named::Enter => self.run(Cmd::Open),
                Named::Delete | Named::Backspace => self.run(Cmd::Delete),
                _ => Task::none(),
            };
        }
        if !self.config.letter_keys || m.control() || m.alt() || m.logo() {
            return Task::none();
        }
        match text {
            Some("g") if !g => {
                self.after_g = true;
                Task::none()
            }
            Some(t) => Cmd::from_letter(t, g).map_or_else(Task::none, |c| self.run(c)),
            None => Task::none(),
        }
    }

    /// One step back, from whatever is on top.
    fn escape(&mut self) -> Task {
        if self.overlay.is_some() {
            return self.dialog_update(DialogMessage::Close);
        }
        if self.menu.take().is_some() {
            return Task::none();
        }
        if self.writing.is_some() {
            return self.write_update(WriteMessage::Close);
        }
        if !self.chosen.is_empty() {
            self.choose_none();
            return Task::none();
        }
        if self.seek.is_some() && self.open.is_some() {
            return self.seek_update(SeekMessage::Close);
        }
        if self.open.take().is_some() {
            return Task::none();
        }
        self.handle(Message::FindClose)
    }

    pub fn run(&mut self, c: Cmd) -> Task {
        self.menu = None;
        if matches!(self.overlay, Some(Overlay::Palette(_))) {
            self.overlay = None;
        }
        let target = self.target();
        let role = |r| Place::Mail(View::Role(r));
        match c {
            Cmd::Write => self.edit_new(),
            Cmd::Undo => self.undo(),
            Cmd::Next | Cmd::Previous if self.among_files() => self.step_file(if c == Cmd::Next { 1 } else { -1 }),
            Cmd::Open if self.among_files() => self.open_file(),
            Cmd::Next | Cmd::Previous if self.place == Place::Drafts && self.find.is_none() => {
                self.step_draft(if c == Cmd::Next { 1 } else { -1 })
            }
            Cmd::Open if self.place == Place::Drafts && self.find.is_none() => match self.draft_at {
                Some(id) if self.saved.iter().any(|s| s.id == id) => self.handle(Message::OpenSaved(id)),
                _ => self.step_draft(0),
            },
            Cmd::Next => self.step(1),
            Cmd::Previous => self.step(-1),
            Cmd::NextLetter | Cmd::LastLetter if self.writing.is_none() => {
                // The words that are looked for have a place of their own
                self.seek = None;
                let there = self.open.as_mut().is_some_and(|o| o.turn(if c == Cmd::NextLetter { 1 } else { -1 }));
                if there { crate::seek::to_hit() } else { Task::none() }
            }
            Cmd::NextLetter | Cmd::LastLetter => Task::none(),
            Cmd::Open => match self.cursor.or(self.rows.first().map(|r| r.thread)) {
                Some(t) => self.open_row(t),
                None => Task::none(),
            },
            Cmd::Back => self.escape(),
            Cmd::Choose | Cmd::ChooseAll if self.among_files() => Task::none(),
            Cmd::Choose => match self.cursor {
                Some(t) => self.handle(Message::Choose(t)),
                None => Task::none(),
            },
            Cmd::ChooseAll => {
                self.chosen = self.rows.iter().map(|r| r.thread).collect();
                // Also those that would have come when the list was scrolled
                self.choosing_all = self.rows.len() >= self.limit && self.limit < MANY;
                if self.choosing_all {
                    self.limit = MANY;
                    return self.refresh();
                }
                Task::none()
            }
            Cmd::FindHere if self.open.is_some() && self.writing.is_none() && !(self.narrow() && self.panel.open) => self.seek_start(),
            Cmd::Print if self.writing.is_none() => self.print(None),
            Cmd::Print => Task::none(),
            Cmd::Find | Cmd::FindHere => text_input::focus(find_id()),
            Cmd::Palette => self.open_palette(),
            Cmd::Agent => self.toggle_panel(),
            Cmd::Summary
            | Cmd::Replies
            | Cmd::Translate
            | Cmd::Check
            | Cmd::Events
            | Cmd::Brief
            | Cmd::Waiting
            | Cmd::Silent
            | Cmd::Tidy => self.ask_for(c),
            Cmd::Sync => {
                if let Some(p) = &self.post {
                    p.job(Job::All(Command::Sync));
                    // The one that is looked at does not wait for its turn
                    if let Place::Mail(View::Folder(id)) = self.place
                        && let Some(f) = self.folders.iter().find(|f| f.id == id)
                    {
                        p.job(Job::Tell(f.account, Command::Folder(id)));
                    }
                }
                self.refresh()
            }
            Cmd::OnlyUnread => self.handle(Message::OnlyUnread(!self.only_unread)),
            Cmd::NextTab => {
                let next = match self.tab {
                    Category::Main => Category::Notice,
                    Category::Notice => Category::News,
                    Category::News => Category::Main,
                };
                if self.parted() { self.handle(Message::Tab(next)) } else { Task::none() }
            }
            Cmd::Sidebar => {
                let shown = if self.tight() { &mut self.peek } else { &mut self.sidebar };
                *shown = !*shown;
                Task::none()
            }
            Cmd::Larger | Cmd::Smaller | Cmd::UsualSize => {
                let now = self.config.text_size.clamp(80, 200);
                self.config.text_size = match c {
                    Cmd::Larger => (now + 10).min(200),
                    Cmd::Smaller => (now - 10).max(80),
                    _ => 100,
                };
                self.save_config()
            }
            Cmd::Inbox => self.go(INBOX),
            Cmd::Starred => self.go(Place::Mail(View::Starred)),
            Cmd::Snoozed => self.go(Place::Mail(View::Snoozed)),
            Cmd::Sent => self.go(role(Role::Sent)),
            Cmd::Drafts => self.go(Place::Drafts),
            Cmd::Files => self.go(Place::Files),
            Cmd::Archived => self.go(role(Role::Archive)),
            Cmd::Spammed => self.go(role(Role::Junk)),
            Cmd::Trash => self.go(role(Role::Trash)),
            Cmd::Login => {
                self.login = Some(LoginPage::default());
                self.ask(Dialog::Login)
            }
            Cmd::Lists => self.show_lists(),
            Cmd::Settings => {
                self.look_up();
                self.standard = kuvert_core::standard::is_ours();
                self.ask(Dialog::settings())
            }
            Cmd::Keys => self.ask(Dialog::Keys),
            Cmd::Quit => self.quit(),
            _ => self.run_on(c, &target),
        }
    }

    /// What only the settings and the templates' menu show.
    pub fn look_up(&mut self) {
        if let Some(p) = &self.post {
            self.blocked = p.store.blocked().unwrap_or_default();
            self.rules = p.store.rules().unwrap_or_default();
            self.templates = p.store.templates().unwrap_or_default();
            self.groups = p.store.groups().unwrap_or_default();
        }
    }

    /// Whether all of them are so: those in the list, or the open one when it
    /// was opened from elsewhere.
    fn all_are(&self, target: &[i64], row: impl Fn(&Row) -> bool, open: impl Fn(&crate::reader::Conversation) -> bool) -> bool {
        let mut rows = self.rows.iter().filter(|r| target.contains(&r.thread)).peekable();
        if rows.peek().is_some() { rows.all(row) } else { self.open.as_ref().is_some_and(open) }
    }

    /// What is done with conversations.
    fn dropped(&mut self, s: Spot, all: &[i64]) -> Task {
        match s {
            // What it is there already
            Spot::Do(Cmd::ToInbox) if self.place == INBOX && self.find.is_none() => Task::none(),
            Spot::Do(Cmd::Spam) if self.place == Place::Mail(View::Role(Role::Junk)) && self.find.is_none() => Task::none(),
            Spot::Do(Cmd::Delete) if self.place == Place::Mail(View::Role(Role::Trash)) && self.find.is_none() => Task::none(),
            // It would take the star away from one that has it
            Spot::Do(Cmd::Star) => self.mark(all, true, true),
            Spot::Do(c) => self.run_on(c, all),
            Spot::Folder(id) if self.place == Place::Mail(View::Folder(id)) && self.find.is_none() => Task::none(),
            Spot::Folder(id) => {
                let Some(f) = self.folders.iter().find(|f| f.id == id) else { return Task::none() };
                if self.accounts_of(all).iter().any(|a| *a != f.account) {
                    return self.say(tr("Mappen hör till ett annat konto.", "The folder belongs to another account."));
                }
                let name = f.words();
                let words = if sv() { format!("Flyttat till {name}") } else { format!("Moved to {name}") };
                self.moving(all, words, move |s, ids| s.move_to_folder(ids, id, PATIENCE))
            }
        }
    }

    fn run_on(&mut self, c: Cmd, target: &[i64]) -> Task {
        if target.is_empty() {
            return Task::none();
        }
        let here = match self.place {
            Place::Mail(View::Role(r)) if self.find.is_none() => Some(r),
            _ => None,
        };
        match c {
            Cmd::Reply => self.answer(compose::Kind::Reply, target[0]),
            Cmd::ReplyAll => self.answer(compose::Kind::ReplyAll, target[0]),
            Cmd::Forward => self.answer(compose::Kind::Forward, target[0]),
            Cmd::Archive if here == Some(Role::Archive) => Task::none(),
            Cmd::Archive => self.move_to(target, Role::Archive),
            Cmd::ToInbox => {
                // Snoozed ones are in the inbox already, and only sleep
                if self.place == Place::Mail(View::Snoozed) {
                    let Some(post) = self.post.clone() else { return Task::none() };
                    let ids = self.messages_of(target);
                    let shown = self.take_out(target);
                    return Task::batch([shown, self.write_down(move || post.store.snooze(&ids, None))]);
                }
                self.move_to(target, Role::Inbox)
            }
            Cmd::Delete if here == Some(Role::Trash) => {
                let ids = self.messages_of(target);
                self.ask(Dialog::DeleteForever(target.to_vec(), ids, false))
            }
            Cmd::Delete => self.move_to(target, Role::Trash),
            Cmd::Spam if here == Some(Role::Junk) => self.move_to(target, Role::Inbox),
            Cmd::Spam => self.move_to(target, Role::Junk),
            Cmd::Mute => {
                let Some(post) = self.post.clone() else { return Task::none() };
                let on = !self.all_are(target, |r| r.muted, |c| post.store.is_muted(c.thread).unwrap_or(false));
                let ids = self.messages_of(target);
                if !on {
                    let t = self.write_down(move || post.store.mute(&ids, false));
                    return Task::batch([t, self.say(tr("Inte tystat längre", "No longer muted"))]);
                }
                let accounts = self.accounts_of(target);
                let inbox = here == Some(Role::Inbox);
                let shown = if inbox { self.take_out(target) } else { Task::none() };
                let all = ids.clone();
                let work = move || {
                    post.store.mute(&ids, true)?;
                    // Muted it is, also when there is no archive to move it to
                    let v = if inbox { post.store.move_to(&ids, Role::Archive, PATIENCE).unwrap_or_default() } else { vec![] };
                    post.work(accounts);
                    Ok(v)
                };
                Task::batch([shown, blocking(work, move |r| Message::Muted(all, r))])
            }
            Cmd::Block => {
                let Some(post) = &self.post else { return Task::none() };
                match post.store.sender_in(target[0], &self.own()) {
                    Ok(Some(e)) => self.handle(Message::Block(e, target[..1].to_vec())),
                    Ok(None) => self.say(tr("Här finns ingen annan avsändare.", "There is no other sender here.")),
                    Err(e) => self.say(e),
                }
            }
            Cmd::Star => {
                let on = !self.all_are(target, |r| r.starred, |c| c.letters.iter().any(|l| l.m.flags.starred));
                self.mark(target, true, on)
            }
            Cmd::Read => self.mark(target, false, true),
            Cmd::Unread => {
                // Open, it would be read again at once
                let t = self.mark(target, false, false);
                if self.open.as_ref().is_some_and(|c| target.contains(&c.thread)) {
                    self.open = None;
                }
                t
            }
            Cmd::Snooze | Cmd::MoveTo => {
                if !target.iter().any(|t| self.chosen.contains(t)) {
                    self.choose_none();
                    self.cursor = Some(target[0]);
                    if self.open.as_ref().is_some_and(|c| c.thread != target[0]) {
                        self.open = None;
                    }
                }
                if c == Cmd::Snooze {
                    return self.ask(Dialog::Snooze);
                }
                // One conversation is with somebody, whose mail may all go there
                self.look_up();
                let who = self.post.as_ref().filter(|_| target.len() == 1).and_then(|p| p.store.sender_in(target[0], &self.own()).ok()?);
                let account = self.accounts_of(target).into_iter().next();
                let always = who.zip(account).map(|(email, account)| {
                    let was = self.rules.iter().find(|(a, e, _)| *a == account && e.eq_ignore_ascii_case(&email)).map(|r| r.2);
                    Always { account, email, on: was.is_some(), was }
                });
                self.ask(Dialog::Folders(String::new(), always))
            }
            _ => Task::none(),
        }
    }

    pub fn delete_forever(&mut self, threads: &[i64], ids: Vec<i64>) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        // Not all of them have to be in the list
        let accounts: Vec<i64> = self.accounts.iter().map(|a| a.id).collect();
        let shown = self.take_out(threads);
        let t = self.write_down(move || {
            post.store.delete(&ids)?;
            post.work(accounts);
            Ok(())
        });
        Task::batch([shown, t])
    }
}

/// A new message, with a warning, the code in it or how it begins.
fn said(store: &store::Store, m: store::Message) -> (store::Message, String) {
    if m.head.auth == Auth::Fail {
        return (
            m,
            tr("Kan vara en bluff: det är inte avsändaren som har skickat det.", "May be a scam: the sender did not send it.").into(),
        );
    }
    let Some(raw) = store.body(m.id).ok().flatten() else { return (m, String::new()) };
    let body = message::body(&raw);
    let page = &body.page;
    let notes = trust::notes(&m.head, &store.known(&m).unwrap_or_default(), &page.links(), &body.attachments);
    if let Some(n) = notes.into_iter().find(|n| n.level == trust::Level::Danger) {
        return (m, n.words);
    }
    let s = match codes::code_of(&m.head, &page.words(false, false)) {
        Some(code) => format!("{} {code}", tr("Kod:", "Code:")),
        None => message::preview(page).chars().take(140).collect(),
    };
    (m, s)
}

/// With what can be done with one message without the window.
fn notify_of(thread: i64, one: Option<(i64, i64)>, title: String, body: String) -> Task {
    let others = match one {
        Some(_) => vec![("archive", Cmd::Archive.title()), ("read", Cmd::Read.title())],
        None => vec![],
    };
    future(async move {
        match (notify::show(title, body, others).await, one) {
            (Some(notify::Pressed::Open(token)), _) => Message::Pressed(thread, token),
            (Some(notify::Pressed::Other(what)), Some((account, id))) => Message::Handled(account, id, what == "archive"),
            _ => Message::Nothing,
        }
    })
}
