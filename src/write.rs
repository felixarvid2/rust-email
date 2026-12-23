//! Writing a message: to whom, about what, and the words. Drafts are kept on
//! this computer by themselves, and what is sent waits a little for a change
//! of mind.

use std::path::PathBuf;
use std::sync::Arc;

use cosmic::Element;
use cosmic::iced::advanced::text::Wrapping;
use cosmic::iced::advanced::widget::Operation;
use cosmic::iced::advanced::widget::operation::{Focusable, Outcome};
use cosmic::iced::alignment::Vertical;
use cosmic::iced::clipboard::dnd::DndAction;
use cosmic::iced::clipboard::mime::AllowedMimeTypes;
use cosmic::iced::keyboard::{Key, Modifiers};
use cosmic::iced::{Length, Rectangle};
use cosmic::widget::text_editor::{Action, Cursor, Edit, Position};
use cosmic::widget::{Id, button, checkbox, column, container, popover, row, text, text_editor, text_input};
use kuvert_core::address::{Address, parse_list};
use kuvert_core::ask::Tone;
use kuvert_core::compose::{self, Draft, Kind};
use kuvert_core::html::{Block, Source};
use kuvert_core::{files, size, sv, tr, when};

use crate::app::{App, Left, Menu, Message, Overlay, Task, Undo, blocking, future};
use crate::art;
use crate::cmd::Cmd;
use crate::dialogs::Dialog;
use crate::history::{Change, History, State};
use crate::panel::PanelMessage;
use crate::reader::{menu, paper, plate};
use crate::spelling::{SpellMessage, Spelling, marked, strip};
use crate::style::{Look, act, choice, color, dot, fill, gap, icon_button, line, quiet, small, tinted};

/// Seconds of quiet after which a draft is kept.
const REST: u64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    To,
    Cc,
    Bcc,
}

/// What was put in the archive when an answer was sent.
type Moves = Vec<(i64, kuvert_core::store::Op)>;

/// Whom the user may mean by what is written so far.
#[derive(Debug, Clone, PartialEq)]
pub enum Hint {
    One(Address),
    Group(String, Vec<Address>),
}

#[derive(Debug, Clone)]
pub enum WriteMessage {
    Who(Field, String),
    Suggested(u64, Vec<Hint>),
    /// One of the suggested.
    Take(usize),
    Subject(String),
    /// Tab, in one of the fields, or in the subject.
    Next(Option<Field>),
    Body(Action),
    MoreFields,
    /// All that it goes to are to have a name together.
    KeepGroup,
    /// The account, and which of its other addresses, if any.
    From(i64, String),
    /// What was written, or what was taken back.
    Undo,
    Redo,
    Bold,
    Italic,
    List,
    AddFiles,
    Added(Vec<PathBuf>),
    /// Files are held over the window, or no longer.
    Over(bool),
    Dropped(Vec<u8>),
    DropFile(usize),
    NoQuote,
    ShowQuote,
    Save(u64),
    /// At once, or at a time.
    Send(Option<i64>),
    /// At once, and the conversation leaves the inbox.
    SendArchive,
    /// The user has seen what there is to doubt.
    SendAnyway(Option<i64>),
    Queued(u64, Result<(i64, Moves), String>, Option<i64>),
    /// Days until the user wants to know that nobody has answered.
    Remind(Option<u32>),
    Template(i64),
    KeepTemplate,
    Close,
    Discard,
    Ready(Box<Draft>, i64),
    /// One from the server, and what the user has to know of it.
    GoOn(Box<Draft>, i64, String),
    /// All of a draft on the server has to be fetched first.
    NotHere(i64, i64),
    /// The field for the agent.
    Agent,
    Wish(String),
    AskAgent,
    /// The agent is to write as the user does.
    LikeMe(bool),
    Tone(Tone),
    /// Whether there is anything to put right before it is sent.
    Review,
    Spell(SpellMessage),
    /// What is on the clipboard: words, a picture or files.
    Paste,
    Pasted(Option<Arc<Pasted>>),
}

pub struct Writing {
    pub id: u64,
    pub account: i64,
    pub draft: Draft,
    pub body: text_editor::Content<cosmic::Renderer>,
    /// Which of the kept drafts it is.
    saved: Option<i64>,
    /// Goes up with every change; what is kept is of a certain turn.
    turn: u64,
    kept: u64,
    more: bool,
    quote: bool,
    suggested: Vec<Hint>,
    field: Field,
    sending: bool,
    /// What it answers goes to the archive when it is sent.
    archive: bool,
    /// Files are held over it.
    over: bool,
    /// The agent's field is open, and what is written in it.
    pub agent: bool,
    pub wish: String,
    /// The agent is writing.
    pub busy: bool,
    pub spelling: Spelling,
    history: History,
}

/// The files of a message that is sent on are copies that are gone when the
/// session ends, but the message is still there.
fn again(store: &kuvert_core::store::Store, d: &mut Draft) {
    if d.files.iter().all(|p| p.exists()) {
        return;
    }
    let named = store.body_named(&d.source).ok().flatten();
    for (path, id, index) in &mut d.carried {
        let Some(old) = d.files.iter_mut().find(|p| *p == path && !p.exists()) else { continue };
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let raw = named.clone().or_else(|| store.body(*id).ok().flatten()).unwrap_or_default();
        if let Some(p) = kuvert_core::message::attachment(&raw, *index).and_then(|b| files::temporary(&name, &b).ok()) {
            old.clone_from(&p);
            *path = p;
        }
    }
}

/// From another program, and what kind it is.
#[derive(Debug)]
pub struct Pasted(Vec<u8>, String);

impl TryFrom<(Vec<u8>, String)> for Pasted {
    type Error = ();

    fn try_from((data, kind): (Vec<u8>, String)) -> Result<Self, ()> {
        Ok(Self(data, kind))
    }
}

impl AllowedMimeTypes for Pasted {
    /// The first of these that there is. Words before pictures: those who
    /// copy words in an office program get a picture of them too.
    fn allowed() -> std::borrow::Cow<'static, [String]> {
        ["text/uri-list", "text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "image/png", "image/jpeg", "image/webp", "image/gif"]
            .map(String::from)
            .to_vec()
            .into()
    }
}

fn state(body: &text_editor::Content<cosmic::Renderer>) -> State {
    let p = body.cursor().position;
    (body.text(), (p.line, p.column))
}

impl Writing {
    pub fn set_text(&mut self, s: &str) {
        if self.body.text().trim_end() == s.trim_end() {
            return;
        }
        self.history.before(Change::Other, || state(&self.body));
        self.put(s);
        self.turn += 1;
    }

    /// Another text in the same editor: a new one would not be marked.
    fn put(&mut self, s: &str) {
        self.body.perform(Action::SelectAll);
        self.edit(if s.is_empty() { Edit::Delete } else { Edit::Paste(Arc::new(s.to_string())) });
    }

    fn edit(&mut self, e: Edit) {
        self.body.perform(Action::Edit(e));
    }

    /// Instead of what is chosen.
    pub fn paste(&mut self, s: String) {
        self.history.before(Change::Other, || state(&self.body));
        self.edit(Edit::Paste(Arc::new(s)));
    }

    /// Goes back to what was written before, or forward again.
    fn step(&mut self, back: bool) -> bool {
        let now = state(&self.body);
        let Some((text, (line, column))) = (if back { self.history.undo(now) } else { self.history.redo(now) }) else { return false };
        self.put(&text);
        self.go_to((line, column));
        true
    }

    pub fn go_to(&mut self, (line, column): (usize, usize)) {
        // It may have been written in elsewhere since, and spaces at the end
        // are not kept
        let Some(column) = self.body.line(line).map(|l| l.text.floor_char_boundary(column)) else { return };
        self.body.move_to(Cursor { position: Position { line, column }, selection: None });
    }

    /// Its number among the drafts, and the account.
    pub fn saved_as(&self) -> Option<(i64, i64)> {
        self.saved.filter(|_| !self.sending).map(|id| (id, self.account))
    }

    pub fn is_kept_as(&self, id: i64) -> bool {
        self.saved == Some(id)
    }

    pub fn touched(&mut self) {
        self.turn += 1;
    }

    /// The draft with the words as they are now.
    pub fn now(&self) -> Draft {
        Draft { body: self.body.text().trim_end().to_string(), ..self.draft.clone() }
    }

    fn who(&mut self, f: Field) -> &mut String {
        match f {
            Field::To => &mut self.draft.to,
            Field::Cc => &mut self.draft.cc,
            Field::Bcc => &mut self.draft.bcc,
        }
    }
}

/// The keys that every program one writes in has. Those that make words bold
/// or slanted are only for the text, and are seen to there.
pub fn key(k: &Key, m: Modifiers) -> Option<WriteMessage> {
    let Key::Character(c) = k else { return None };
    if !m.control() || m.alt() || m.logo() {
        return None;
    }
    Some(match (c.to_lowercase().as_str(), m.shift()) {
        ("z", false) => WriteMessage::Undo,
        ("z", true) | ("y", _) => WriteMessage::Redo,
        _ => return None,
    })
}

fn say(m: WriteMessage) -> Message {
    Message::Write(m)
}

fn to_id() -> Id {
    Id::new("to")
}

fn subject_id() -> Id {
    Id::new("subject")
}

/// Puts the cursor in the body: the largest place there is to write in. It
/// has no id, as libcosmic's editor then loses its state when it is moved.
struct ToBody {
    seen: usize,
    largest: Option<(usize, f32)>,
}

struct Nth(usize, usize);

impl Operation<Message> for ToBody {
    fn traverse(&mut self, go: &mut dyn FnMut(&mut dyn Operation<Message>)) {
        go(self);
    }

    fn focusable(&mut self, _: Option<&Id>, b: Rectangle, _: &mut dyn Focusable) {
        let area = b.width * b.height;
        if self.largest.is_none_or(|(_, a)| area > a) {
            self.largest = Some((self.seen, area));
        }
        self.seen += 1;
    }

    fn finish(&self) -> Outcome<Message> {
        self.largest.map_or(Outcome::None, |(n, _)| Outcome::Chain(Box::new(Nth(n, 0))))
    }
}

impl Operation<Message> for Nth {
    fn traverse(&mut self, go: &mut dyn FnMut(&mut dyn Operation<Message>)) {
        go(self);
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        if self.1 == self.0 {
            state.focus();
        } else {
            state.unfocus();
        }
        self.1 += 1;
    }
}

pub fn to_body() -> Task {
    cosmic::iced::runtime::task::widget(ToBody { seen: 0, largest: None }).map(cosmic::Action::App)
}

/// The part after the last comma: the address that is being written.
fn last_part(s: &str) -> (&str, &str) {
    let mut quoted = false;
    let mut at = 0;
    for (i, c) in s.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' | ';' if !quoted => at = i + 1,
            _ => {}
        }
    }
    (&s[..at], s[at..].trim_start())
}

impl App {
    pub fn default_account(&self) -> i64 {
        self.account.or(self.accounts.first().map(|a| a.id)).unwrap_or_default()
    }

    fn signature(&self, account: i64) -> String {
        match self.account_of(account).map(|a| a.signature.trim()) {
            Some(s) if !s.is_empty() => format!("\n\n{s}"),
            _ => String::new(),
        }
    }

    pub fn edit_new(&mut self) -> Task {
        let account = self.default_account();
        let body = self.signature(account);
        self.edit(account, Draft { body, ..Draft::default() }, None)
    }

    pub fn write_to(&mut self, mailto: &str) -> Task {
        // Nobody to send from yet: it waits for the login
        if self.accounts.is_empty() {
            return Task::none();
        }
        let Some(mut d) = Draft::from_mailto(mailto) else { return Task::none() };
        let account = self.default_account();
        d.body.push_str(&self.signature(account));
        self.edit(account, d, None)
    }

    /// Opens a draft, and puts away the one that is open.
    pub fn edit(&mut self, account: i64, mut draft: Draft, saved: Option<i64>) -> Task {
        let away = match self.put_away() {
            Ok(t) => t,
            Err(t) => return t,
        };
        self.going_on = None;
        if let Some(post) = &self.post {
            again(&post.store, &mut draft);
        }
        let id = self.id();
        // There is one to go back to, and that is the last
        self.parked = None;
        self.overlay = None;
        self.menu = None;
        let focus = if draft.to.trim().is_empty() {
            text_input::focus(to_id())
        } else if draft.subject.trim().is_empty() {
            text_input::focus(subject_id())
        } else {
            to_body()
        };
        let more = !draft.cc.trim().is_empty() || !draft.bcc.trim().is_empty();
        self.peek = false;
        self.writing = Some(Writing {
            id,
            account,
            body: text_editor::Content::with_text(&draft.body),
            draft,
            saved,
            turn: 0,
            kept: 0,
            more,
            quote: false,
            suggested: vec![],
            field: Field::To,
            sending: false,
            archive: false,
            over: false,
            agent: false,
            wish: String::new(),
            busy: false,
            spelling: Spelling::default(),
            history: History::default(),
        });
        self.after_words(&self.signature(account));
        self.learn_names();
        Task::batch([away, focus, self.load_speller()])
    }

    /// Where there is something to go on with, it is gone on with after it.
    fn after_words(&mut self, signature: &str) {
        let Some(w) = &mut self.writing else { return };
        let text = w.body.text();
        let text = text.trim_end();
        let written = text.strip_suffix(signature.trim_end()).unwrap_or(text).trim_end();
        if let Some((i, last)) = written.split('\n').enumerate().last().filter(|_| !written.is_empty()) {
            w.go_to((i, last.len()));
        }
    }

    /// Answers the last that somebody else has written in a conversation.
    pub fn answer(&mut self, kind: Kind, thread: i64) -> Task {
        let own = self.own();
        let id = match self.open.as_ref().filter(|c| c.thread == thread && !c.letters.is_empty()) {
            Some(c) => c.answered(&own).map(|l| l.m.id),
            None => {
                self.then = Some((kind, thread));
                return self.open_thread(thread);
            }
        };
        id.map_or_else(Task::none, |id| self.answer_letter(kind, id))
    }

    pub fn answer_letter(&mut self, kind: Kind, id: i64) -> Task {
        let Some(l) = self.open.as_ref().and_then(|c| c.letters.iter().find(|l| l.m.id == id)) else { return Task::none() };
        let Some(r) = l.read.clone() else { return self.say(tr("Mejlet har inte kommit än.", "The message has not come yet.")) };
        if r.body.broken && kind == Kind::Forward {
            // Its files would be missing
            return self.say(tr(
                "Kuvert klarar inte att läsa mejlet. Vidarebefordra det som bilaga i stället.",
                "Kuvert is not able to read the message. Forward it as a file instead.",
            ));
        }
        let (head, account, own) = (l.m.head.clone(), l.m.account, self.own());
        // What is marked in it is what the answer is about
        let marked = l.marked().filter(|_| kind != Kind::Forward);
        let mut page = r.body.page.clone();
        // In an answer the pictures are only in the way
        if kind != Kind::Forward {
            page.blocks.retain(|b| !matches!(b, Block::Image { .. }));
            page.quoted = None;
        }
        let html = if kind == Kind::Forward || marked.is_some() { None } else { page.for_letter(|_| None) };
        let mut d = Draft::answer(kind, &head, &marked.unwrap_or_else(|| page.words(false, true)), &own);
        d.quote_html = html.unwrap_or_default();
        d.body = self.signature(account);
        // From the address that it was sent to
        d.from = self.account_of(account).map(|a| a.reached(&head)).unwrap_or_default();
        // Also those that stood in the text, as that is written anew
        let all = r.body.attachments.clone();
        let fetched: std::collections::HashSet<String> = l.fetched.keys().cloned().collect();
        if kind != Kind::Forward {
            return self.edit(account, d, None);
        }
        let (Some(post), pictures) = (self.post.clone(), r.body.pictures.clone()) else { return Task::none() };
        // The files go along, by way of a place that only the user can read
        blocking(
            move || {
                let raw = post.store.body(id).ok().flatten().unwrap_or_default();
                d.source = post.store.name_of(id).unwrap_or_default();
                let mut seen: Vec<(String, usize)> = vec![];
                for a in all {
                    let Some(b) = kuvert_core::message::attachment(&raw, a.index) else { continue };
                    let Ok(p) = files::temporary(&a.name, &b) else { continue };
                    if a.inline
                        && let Some((name, _)) = pictures.iter().find(|(n, x)| *x == b && !seen.iter().any(|s| s.0 == *n))
                    {
                        seen.push((name.clone(), a.index));
                    }
                    d.carried.push((p.clone(), id, a.index));
                    d.files.push(p);
                }
                let place = |s: &Source| match s {
                    Source::Cid(c) => seen.iter().find(|s| s.0 == *c).map(|s| format!("cid:{}", compose::picture(s.1))),
                    // Those that were not fetched may tell the sender who reads it
                    Source::Remote(u) => fetched.contains(u).then(|| u.clone()),
                    Source::Data(_) => None,
                };
                d.quote_html = page.for_letter(place).unwrap_or_default();
                (d, account)
            },
            |(d, a)| say(WriteMessage::Ready(Box::new(d), a)),
        )
    }

    /// A new message with that one in it, as it came.
    pub fn send_as_file(&mut self, id: i64) -> Task {
        let letter = self.open.as_ref().and_then(|c| c.letters.iter().find(|l| l.m.id == id));
        let (Some(l), Some(post)) = (letter, self.post.clone()) else { return Task::none() };
        let (head, account) = (l.m.head.clone(), l.m.account);
        let mut d = Draft { subject: compose::forwarded(&head.subject), body: self.signature(account), ..Draft::default() };
        d.from = self.account_of(account).map(|a| a.reached(&head)).unwrap_or_default();
        let made = move || {
            let raw = post.store.body(id)?.and_then(|raw| kuvert_core::message::attachment(&raw, kuvert_core::message::WHOLE));
            let raw = raw.ok_or_else(|| tr("Mejlet har inte kommit än.", "The message has not come yet."))?;
            let p = files::temporary(&format!("{}.eml", head.title()), &raw)?;
            d.source = post.store.name_of(id)?;
            d.carried.push((p.clone(), id, kuvert_core::message::WHOLE));
            d.files.push(p);
            Ok::<_, String>(d)
        };
        blocking(made, move |r| match r {
            Ok(d) => say(WriteMessage::Ready(Box::new(d), account)),
            Err(e) => Message::Done(Err(e)),
        })
    }

    /// Opens a draft that was begun in another program.
    pub fn go_on(&mut self, id: i64, account: i64) -> Task {
        self.go_on_from(id, account, false)
    }

    /// One that has been sent, to change something in it and send it anew.
    pub fn send_again(&mut self, id: i64, account: i64) -> Task {
        self.go_on_from(id, account, true)
    }

    fn go_on_from(&mut self, id: i64, account: i64, sent: bool) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        let store = post.store.clone();
        let me = self.account_of(account).cloned();
        let read = move || {
            let Some(mut d) = store.draft_from(id)? else { return Ok(None) };
            if sent {
                // It is one of its own, and the old one stays
                d = Draft { kind: Kind::New, answers: String::new(), refs: vec![], copy: String::new(), ..d };
            }
            let raw = store.body(id)?.unwrap_or_default();
            let body = kuvert_core::message::body(&raw);
            let mut lost = vec![];
            if let Some(me) = me {
                let from = kuvert_core::message::head(&raw).from;
                d.from = me.others().into_iter().find(|o| from.is(o)).unwrap_or_default();
                if d.from.is_empty() && !from.email.is_empty() && !from.is(&me.email) {
                    lost.push(if sv() {
                        format!("Utkastet skrevs från {}, men skickas från {}.", from.email, me.email)
                    } else {
                        format!("The draft was written from {}, but is sent from {}.", from.email, me.email)
                    });
                }
            }
            if body.page.blocks.iter().any(|b| matches!(b, Block::Image { source: Source::Remote(_), .. })) {
                lost.push(tr("Bilderna i texten följer inte med.", "The pictures in the text do not come along.").into());
            }
            for a in body.attachments {
                // One that is left out here would be missing when it is sent
                let b = kuvert_core::message::attachment(&raw, a.index).ok_or_else(|| a.name.clone())?;
                let p = files::temporary(&a.name, &b)?;
                d.carried.push((p.clone(), id, a.index));
                d.files.push(p);
            }
            Ok(Some((d, lost.join(" "))))
        };
        blocking(read, move |r: Result<Option<(Draft, String)>, String>| match r {
            Ok(Some((d, lost))) => say(WriteMessage::GoOn(Box::new(d), account, lost)),
            Ok(None) if sent => Message::Done(Err(tr("Mejlet har inte kommit än.", "The message has not come yet.").into())),
            Ok(None) => say(WriteMessage::NotHere(id, account)),
            Err(e) => Message::Done(Err(e)),
        })
    }

    /// Throws a draft away, here and on the server, where it can be found in
    /// the trash.
    pub fn discard(&mut self, saved: Option<i64>, account: i64, draft: Draft, message: Option<i64>) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        if saved.is_none() && draft.is_empty() && draft.copy.is_empty() && message.is_none() {
            return Task::none();
        }
        blocking(
            move || {
                let mut draft = draft;
                if let Some(was) = saved.map(|id| post.store.drop_draft(id)).transpose()?.flatten() {
                    (draft.copy, draft.mine) = (was.copy, was.mine);
                }
                // Whatever comes of that one, this can be taken back
                let mut moves = post.store.trash_draft(account, &draft).unwrap_or_default();
                if let Some(id) = message {
                    moves.extend(post.store.move_to(&[id], kuvert_core::store::Role::Trash, crate::app::PATIENCE)?);
                }
                post.work([account]);
                // One that is only on the server comes back by itself
                Ok((message.is_none().then(|| Box::new(draft)), moves))
            },
            move |r| Message::Discarded(account, r),
        )
    }

    /// Something was changed: kept when it has been quiet for a while.
    pub fn changed(&mut self) -> Task {
        let Some(w) = &mut self.writing else { return Task::none() };
        w.turn += 1;
        let turn = w.turn;
        future(async move {
            tokio::time::sleep(std::time::Duration::from_secs(REST)).await;
            say(WriteMessage::Save(turn))
        })
    }

    /// Writes the draft down if it has changed. At once, and not beside: then
    /// it cannot be kept twice, or after it was sent.
    pub fn keep(&mut self) -> Result<bool, String> {
        let (Some(w), Some(post)) = (&mut self.writing, &self.post) else { return Ok(false) };
        if w.kept == w.turn || w.sending || (w.saved.is_none() && w.now().is_empty()) {
            return Ok(false);
        }
        w.saved = Some(post.store.save_draft(w.saved, w.account, &w.now())?);
        w.kept = w.turn;
        Ok(true)
    }

    pub fn save_now(&mut self) -> Task {
        match self.keep() {
            Ok(true) => self.refresh(),
            Ok(false) => Task::none(),
            Err(e) => self.say(e),
        }
    }

    /// The draft goes among the drafts, if there is anything in it. If that
    /// does not go well it stays where it is, and so does all else: it is
    /// nowhere but in the window.
    pub fn put_away(&mut self) -> Result<Task, Task> {
        let t = match self.keep() {
            Ok(true) => self.refresh(),
            Ok(false) => Task::none(),
            Err(e) => return Err(self.say(format!("{} {e}", tr("Utkastet kunde inte sparas.", "The draft could not be saved.")))),
        };
        if let Some(w) = self.writing.take() {
            self.panel.stop_draft();
            let d = &w.draft;
            let about = [d.subject.trim(), d.to.trim(), tr("(inget ämne)", "(no subject)")].into_iter().find(|s| !s.is_empty());
            self.left =
                w.saved.filter(|_| !w.sending).map(|id| Left { id, about: about.unwrap_or_default().to_string(), at: state(&w.body).1 });
            if let (Some(id), Some(post)) = (w.saved, &self.post)
                && post.store.put_down(id).unwrap_or_default()
            {
                post.work([w.account]);
            }
        }
        Ok(t)
    }

    #[allow(clippy::too_many_lines)]
    pub fn write_update(&mut self, m: WriteMessage) -> Task {
        if let WriteMessage::Ready(d, a) = m {
            return self.edit(a, *d, None);
        }
        if let WriteMessage::GoOn(d, a, lost) = m {
            let t = self.edit(a, *d, None);
            return if lost.is_empty() { t } else { Task::batch([t, self.say(lost)]) };
        }
        if let WriteMessage::Spell(m) = m {
            return self.spell_update(m);
        }
        if let WriteMessage::NotHere(id, account) = m {
            self.going_on = Some(id);
            if let Some(post) = &self.post {
                post.job(crate::post::Job::Tell(account, kuvert_core::engine::Command::Body(id)));
            }
            return self.say(tr("Hämtar utkastet …", "Getting the draft …"));
        }
        if let WriteMessage::Queued(which, r, at) = m {
            return self.queued(which, r, at);
        }
        let Some(w) = &mut self.writing else { return Task::none() };
        match m {
            WriteMessage::Who(f, s) => {
                let start = last_part(&s).1.trim().to_string();
                *w.who(f) = s;
                w.field = f;
                w.suggested.clear();
                let t = self.changed();
                let (Some(post), Some(w)) = (self.post.clone(), &self.writing) else { return t };
                if start.is_empty() {
                    return t;
                }
                let turn = w.turn;
                let find = move || {
                    let with = |name: &str| name.to_lowercase().split(' ').any(|w| w.starts_with(&start.to_lowercase()));
                    let groups = post
                        .store
                        .groups()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|g| with(&g.name) || g.name.eq_ignore_ascii_case(&start));
                    let mut v: Vec<Hint> = groups.take(3).map(|g| Hint::Group(g.name, parse_list(&g.body))).collect();
                    v.extend(post.store.people(&start, 5).unwrap_or_default().into_iter().map(Hint::One));
                    v
                };
                let find = blocking(find, move |v| say(WriteMessage::Suggested(turn, v)));
                Task::batch([t, find])
            }
            WriteMessage::Suggested(turn, v) => {
                if w.turn == turn {
                    // What is written in full needs no help
                    let field = w.field;
                    let written = last_part(w.who(field)).1.to_string();
                    w.suggested = v.into_iter().filter(|h| !matches!(h, Hint::One(a) if a.full() == written || a.is(&written))).collect();
                }
                Task::none()
            }
            WriteMessage::Take(i) => {
                if let Some(h) = w.suggested.get(i).cloned() {
                    let field = w.field;
                    let there = last_part(w.who(field)).0.to_string();
                    let new = match h {
                        Hint::One(a) => vec![a],
                        // Nobody gets it twice
                        Hint::Group(_, all) => {
                            let others = [Field::To, Field::Cc, Field::Bcc].into_iter().filter(|f| *f != field);
                            let mut had: Vec<Address> = others.flat_map(|f| parse_list(w.who(f))).collect();
                            had.extend(parse_list(&there));
                            all.into_iter().filter(|a| !had.iter().any(|h| h.is(&a.email))).collect()
                        }
                    };
                    let mut s = there.trim_end().to_string();
                    for a in new {
                        s.push_str(if s.is_empty() { "" } else { " " });
                        s.push_str(&a.full());
                        s.push(',');
                    }
                    if !s.is_empty() {
                        s.push(' ');
                    }
                    *w.who(field) = s;
                    w.suggested.clear();
                }
                let id = match w.field {
                    Field::To => to_id(),
                    f => Id::from(format!("{f:?}")),
                };
                Task::batch([self.changed(), text_input::move_cursor_to_end(id.clone()), text_input::focus(id)])
            }
            WriteMessage::Subject(s) => {
                w.draft.subject = s;
                self.changed()
            }
            WriteMessage::Next(f) => {
                // Half a name is of no use, and the first of the suggested is
                // likely the one
                if let Some(f) = f
                    && f == w.field
                    && !w.suggested.is_empty()
                    && !last_part(w.who(f)).1.contains('@')
                {
                    return self.write_update(WriteMessage::Take(0));
                }
                w.suggested.clear();
                let more = w.more;
                self.learn_names();
                match f {
                    Some(Field::To) if more => text_input::focus(Id::new("Cc")),
                    Some(Field::Cc) => text_input::focus(Id::new("Bcc")),
                    Some(_) => text_input::focus(subject_id()),
                    None => to_body(),
                }
            }
            // A press elsewhere is perhaps on the button that makes it bold
            WriteMessage::Body(Action::ClearSelection) => Task::none(),
            WriteMessage::Body(a) => {
                let edit = a.is_edit();
                if let Action::Edit(Edit::Enter) = a
                    && let Some(t) = self.enter_in_list()
                {
                    return t;
                }
                let Some(w) = &mut self.writing else { return Task::none() };
                match Change::of(&a) {
                    Some(k) => w.history.before(k, || state(&w.body)),
                    None if matches!(a, Action::Scroll { .. }) => {}
                    None => w.history.moved(),
                }
                w.body.perform(a);
                w.suggested.clear();
                let word = self.look_at_word(edit);
                if edit { Task::batch([self.changed(), word]) } else { word }
            }
            WriteMessage::KeepGroup => self.ask(Dialog::Group(String::new(), self.together())),
            WriteMessage::MoreFields => {
                w.more = !w.more;
                Task::none()
            }
            WriteMessage::From(a, other) => {
                let old = self.signature(self.writing.as_ref().map_or(0, |w| w.account));
                let new = self.signature(a);
                self.menu = None;
                let Some(w) = &mut self.writing else { return Task::none() };
                w.account = a;
                w.draft.from = other;
                let words = w.body.text();
                if let Some(s) = words.trim_end().strip_suffix(old.trim_end()).filter(|_| !old.is_empty()) {
                    w.set_text(&format!("{s}{new}"));
                }
                self.changed()
            }
            WriteMessage::Undo | WriteMessage::Redo => {
                if !w.step(matches!(m, WriteMessage::Undo)) {
                    return Task::none();
                }
                let word = self.look_at_word(true);
                Task::batch([self.changed(), word])
            }
            WriteMessage::Bold => self.around("**"),
            WriteMessage::Italic => self.around("*"),
            WriteMessage::List => {
                let words = w.body.selection().unwrap_or_default();
                let empty = w.body.line(w.body.cursor().position.line).is_none_or(|l| l.text.trim().is_empty());
                let point = |l: &str| if l.trim().is_empty() { String::new() } else { format!("- {l}") };
                let new = match words.is_empty() {
                    true if empty => "- ".to_string(),
                    true => "\n- ".to_string(),
                    false => words.lines().map(point).collect::<Vec<_>>().join("\n"),
                };
                Task::batch([self.paste(new), to_body()])
            }
            WriteMessage::AddFiles => future(async {
                let d = cosmic::dialog::file_chooser::open::Dialog::new().title(tr("Bifoga filer", "Attach files"));
                match d.open_files().await {
                    Ok(r) => say(WriteMessage::Added(r.urls().iter().filter_map(|u| u.to_file_path().ok()).collect())),
                    Err(cosmic::dialog::file_chooser::Error::Cancelled) => Message::Nothing,
                    Err(e) => Message::Done(Err(e.to_string())),
                }
            }),
            WriteMessage::Added(v) => {
                for p in v {
                    if !w.draft.files.contains(&p) {
                        w.draft.files.push(p);
                    }
                }
                self.changed()
            }
            WriteMessage::Over(on) => {
                w.over = on;
                Task::none()
            }
            WriteMessage::Dropped(list) => {
                w.over = false;
                blocking(
                    move || files::dropped(&list),
                    |v| {
                        if v.is_empty() {
                            let words = tr(
                                "Bara filer på datorn kan bifogas, inte mappar.",
                                "Only files on the computer can be attached, not folders.",
                            );
                            return Message::Done(Err(words.into()));
                        }
                        say(WriteMessage::Added(v))
                    },
                )
            }
            WriteMessage::Paste => {
                cosmic::iced::clipboard::read_data::<Pasted>().map(|p| cosmic::Action::App(say(WriteMessage::Pasted(p.map(Arc::new)))))
            }
            WriteMessage::Pasted(p) => {
                let Some(p) = p else { return Task::none() };
                let Pasted(data, kind) = &*p;
                if let Some(end) = kind.strip_prefix("image/") {
                    let n =
                        w.draft.files.iter().filter(|p| p.parent().and_then(|p| p.parent()).is_some_and(|p| p.ends_with("pasted"))).count();
                    let name = format!("{}{}.{end}", tr("bild", "picture"), if n == 0 { String::new() } else { format!("-{}", n + 1) });
                    return blocking(
                        move || files::pasted(&name, &p.0),
                        |r| match r {
                            Ok(p) => say(WriteMessage::Added(vec![p])),
                            Err(e) => Message::Done(Err(e)),
                        },
                    );
                }
                if kind == "text/uri-list" {
                    let v = files::dropped(data);
                    if !v.is_empty() {
                        return self.write_update(WriteMessage::Added(v));
                    }
                }
                let words = String::from_utf8_lossy(data).replace("\r\n", "\n").replace(['\r', '\0'], "");
                let link = w.body.selection().and_then(|s| compose::link(&s, &words));
                if words.is_empty() { Task::none() } else { self.paste(link.unwrap_or(words)) }
            }
            WriteMessage::DropFile(i) => {
                if i < w.draft.files.len() {
                    w.draft.files.remove(i);
                }
                self.changed()
            }
            WriteMessage::NoQuote => {
                w.draft.quote.clear();
                w.draft.quote_html.clear();
                w.draft.quote_head.clear();
                self.changed()
            }
            WriteMessage::ShowQuote => {
                w.quote = !w.quote;
                Task::none()
            }
            WriteMessage::Save(turn) => {
                if w.turn == turn {
                    self.save_now()
                } else {
                    Task::none()
                }
            }
            WriteMessage::Send(_) | WriteMessage::SendArchive => {
                let d = w.now();
                w.archive = matches!(m, WriteMessage::SendArchive);
                let at = if let WriteMessage::Send(at) = m { at } else { None };
                self.menu = None;
                if let Some(p) = d.problem() {
                    return self.say(p);
                }
                let doubts = d.doubts();
                if doubts.is_empty() { self.send(at) } else { self.ask(Dialog::SendAnyway(doubts, at)) }
            }
            WriteMessage::SendAnyway(at) => {
                self.overlay = None;
                self.send(at)
            }
            WriteMessage::Remind(d) => {
                w.draft.remind = d;
                self.menu = None;
                self.changed()
            }
            WriteMessage::Template(id) => {
                self.menu = None;
                match self.templates.iter().find(|t| t.id == id).map(|t| t.body.clone()) {
                    Some(b) => self.paste(b),
                    None => Task::none(),
                }
            }
            WriteMessage::KeepTemplate => {
                self.menu = None;
                let name = w.draft.subject.trim().chars().take(60).collect();
                if w.body.text().trim().is_empty() {
                    return self.say(tr("Skriv något först.", "Write something first."));
                }
                self.ask(Dialog::Template(name))
            }
            WriteMessage::Close => self.put_away().unwrap_or_else(|t| t),
            // It is on its way, and is taken back from there
            WriteMessage::Discard if w.sending => Task::none(),
            WriteMessage::Discard => {
                let (saved, account, draft) = (w.saved, w.account, w.now());
                self.writing = None;
                self.panel.stop_draft();
                self.discard(saved, account, draft, None)
            }
            WriteMessage::Agent => {
                w.agent = !w.agent;
                if w.agent { text_input::focus(Id::new("wish")) } else { Task::none() }
            }
            WriteMessage::Wish(s) => {
                w.wish = s;
                Task::none()
            }
            WriteMessage::LikeMe(on) => {
                self.config.agent_style = on;
                self.save_config()
            }
            WriteMessage::AskAgent => {
                let wish = w.wish.trim().to_string();
                let no_subject = w.draft.subject.trim().is_empty();
                if wish.is_empty() {
                    return Task::none();
                }
                self.panel_update(PanelMessage::Draft(kuvert_core::ask::Task::Write(wish, no_subject)))
            }
            WriteMessage::Tone(t) => {
                let words = w.body.text();
                if words.trim().is_empty() {
                    return self.say(tr("Skriv något först.", "Write something first."));
                }
                self.panel_update(PanelMessage::Draft(kuvert_core::ask::Task::Rewrite(t, words)))
            }
            WriteMessage::Review => {
                let d = w.now();
                if d.body.trim().is_empty() {
                    return self.say(tr("Skriv något först.", "Write something first."));
                }
                let names: Vec<_> = d.files.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
                let names = if names.is_empty() { "none".into() } else { names.join(", ") };
                let kind = if d.kind == Kind::Forward { "The letter is forwarded below the draft.\n" } else { "" };
                let about = format!("{kind}To: {}\nCc: {}\nSubject: {}\nAttached files: {names}", d.to, d.cc, d.subject);
                self.panel_update(PanelMessage::Ask(kuvert_core::ask::Task::Review(about, d.body)))
            }
            WriteMessage::Ready(..)
            | WriteMessage::GoOn(..)
            | WriteMessage::NotHere(..)
            | WriteMessage::Queued(..)
            | WriteMessage::Spell(_) => Task::none(),
        }
    }

    /// A message has been made ready to go, or could not be. The user may have
    /// left it by then, and begun with another.
    fn queued(&mut self, which: u64, r: Result<(i64, Moves), String>, at: Option<i64>) -> Task {
        let here = self.writing.as_mut().filter(|w| w.id == which);
        let (id, moves) = match (r, here) {
            (Ok(id), here) => {
                if here.is_some() {
                    self.writing = None;
                }
                id
            }
            (Err(e), Some(w)) => {
                w.sending = false;
                return self.toast(e, None, 10);
            }
            (Err(e), None) => {
                let kept = tr("Mejlet skickades inte. Det ligger bland utkasten.", "The message was not sent. It is among the drafts.");
                let t = self.refresh();
                return Task::batch([t, self.toast(format!("{kept} {e}"), None, 15)]);
            }
        };
        let words = match at {
            None if !moves.is_empty() => tr("Skickar, och arkiverar samtalet …", "Sending, and archiving the conversation …").into(),
            Some(t) if sv() => format!("Skickas {}", when::long(t)),
            Some(t) => format!("Will be sent {}", when::long(t)),
            None => tr("Skickar …", "Sending …").into(),
        };
        let seconds = if at.is_some() { 6 } else { u64::from(self.config.undo_seconds) };
        if !moves.is_empty() {
            self.open = None;
        }
        let t = self.refresh();
        if seconds == 0 {
            return t;
        }
        Task::batch([t, self.toast(words, Some(Undo::Send(id, moves)), seconds)])
    }

    /// All that it goes to, once each.
    fn together(&self) -> Vec<Address> {
        let Some(w) = &self.writing else { return vec![] };
        let mut v: Vec<Address> = vec![];
        for a in [&w.draft.to, &w.draft.cc, &w.draft.bcc].into_iter().flat_map(|s| parse_list(s)) {
            if kuvert_core::address::valid(&a.email) && !v.iter().any(|b| b.is(&a.email)) {
                v.push(a);
            }
        }
        v
    }

    pub fn save_template(&mut self, name: &str) -> Task {
        let (Some(w), Some(post)) = (&self.writing, &self.post) else { return Task::none() };
        let words = w.body.text();
        let signature = self.signature(w.account);
        let words = words.trim_end().strip_suffix(signature.trim_end()).unwrap_or(&words).trim_end();
        match post.store.save_template(name, words) {
            Ok(()) => self.say(tr("Mallen är sparad", "The template is saved")),
            Err(e) => self.say(e),
        }
    }

    fn paste(&mut self, s: String) -> Task {
        if let Some(w) = &mut self.writing {
            w.paste(s);
        }
        self.changed()
    }

    /// Enter goes on with a list, and twice ends it.
    fn enter_in_list(&mut self) -> Option<Task> {
        let w = self.writing.as_mut()?;
        let c = w.body.cursor();
        if c.selection.is_some_and(|s| s != c.position) {
            return None;
        }
        let Position { line, column } = c.position;
        let text = w.body.line(line)?.text.to_string();
        let (before, after) = text.split_at_checked(column)?;
        match compose::enter(before, after) {
            compose::Enter::Next(s) => Some(self.paste(format!("\n{s}"))),
            compose::Enter::End => {
                w.history.before(Change::Other, || state(&w.body));
                let at = |column| Position { line, column };
                w.body.move_to(Cursor { position: at(text.len()), selection: Some(at(0)) });
                w.edit(Edit::Delete);
                Some(self.changed())
            }
            compose::Enter::No => None,
        }
    }

    fn around(&mut self, mark: &str) -> Task {
        let words = self.writing.as_ref().and_then(|w| w.body.selection()).unwrap_or_default();
        let t = self.paste(format!("{mark}{words}{mark}"));
        if words.is_empty()
            && let Some(w) = &mut self.writing
        {
            // The words go between them
            let Position { line, column } = w.body.cursor().position;
            w.body.move_to(Cursor { position: Position { line, column: column.saturating_sub(mark.len()) }, selection: None });
        }
        Task::batch([t, to_body()])
    }

    fn send(&mut self, at: Option<i64>) -> Task {
        let from = self.writing.as_ref().and_then(|w| self.account_of(w.account).map(|a| a.address_of(&w.draft.from)));
        let (Some(w), Some(post), Some(from)) = (&mut self.writing, self.post.clone(), from) else { return Task::none() };
        if w.sending {
            return Task::none();
        }
        // First to the disk: something may go wrong on the way
        w.turn += 1;
        if let Err(e) = self.keep() {
            return self.say(e);
        }
        let Some(w) = &mut self.writing else { return Task::none() };
        let which = w.id;
        w.sending = true;
        let (draft, account, saved, archive) = (w.now(), w.account, w.saved, w.archive);
        let wait = i64::from(self.config.undo_seconds);
        blocking(
            move || {
                let built = draft.build(&from)?;
                let id = post.store.send_saved(saved, account, &draft, &built, at.unwrap_or_else(|| when::now() + wait))?;
                // It is on its way, whatever comes of this
                let old = if archive { post.store.answered_in(account, &draft.answers).unwrap_or_default() } else { vec![] };
                let moves = post.store.move_to(&old, kuvert_core::store::Role::Archive, wait.max(crate::app::PATIENCE)).unwrap_or_default();
                post.work([account]);
                Ok((id, moves))
            },
            move |r| say(WriteMessage::Queued(which, r, at)),
        )
    }

    // ── What it looks like ──────────────────────────────────────────────

    pub fn write_view(&self, look: Look) -> Element<'_, Message> {
        let Some(w) = &self.writing else { return gap(1.0, 1.0) };
        let title = match w.draft.kind {
            Kind::New => tr("Nytt mejl", "New message"),
            Kind::Reply => tr("Svar", "Reply"),
            Kind::ReplyAll => tr("Svar till alla", "Reply to all"),
            Kind::Forward => tr("Vidarebefordra", "Forward"),
        };
        let kept = if w.kept == w.turn && w.saved.is_some() { tr("Sparat", "Saved") } else { "" };
        let top = row::with_capacity(5)
            .push(icon_button(
                look,
                "go-previous-symbolic",
                tr("Stäng, utkastet sparas  (Esc)", "Close, the draft is kept  (Esc)").into(),
                false,
                Some(say(WriteMessage::Close)),
            ))
            .push(text::title4(title).font(cosmic::font::semibold()))
            .push(small(kept).class(color(look.faint)).width(Length::Shrink))
            .push(fill())
            .push(icon_button(look, "user-trash-symbolic", tr("Kasta", "Discard").into(), false, Some(say(WriteMessage::Discard))))
            .spacing(8)
            .align_y(Vertical::Center);
        let mut c = column::with_capacity(14).spacing(8);
        if self.own().len() > 1 {
            c = c.push(labelled(look, tr("Från", "From"), self.sender_field(look, w)));
        }
        let mut to = row::with_capacity(3).push(who_field(look, w, Field::To)).spacing(6).align_y(Vertical::Center);
        if !w.more {
            to = to.push(choice(look, tr("Kopia", "Cc"), false, say(WriteMessage::MoreFields)));
        }
        if self.together().len() > 1 {
            to = to.push(icon_button(
                look,
                "kuvert:people",
                tr("Spara mottagarna som en grupp", "Keep the recipients as a group").into(),
                false,
                Some(say(WriteMessage::KeepGroup)),
            ));
        }
        // The suggestions go with their field, so that no other field changes
        // its place and loses the focus
        let mut first = column::with_capacity(2).push(labelled(look, tr("Till", "To"), to.into())).spacing(8);
        if w.field == Field::To {
            first = first.push(suggested(look, w));
        }
        c = c.push(first);
        if w.more {
            let mut rest = column::with_capacity(3)
                .push(labelled(look, tr("Kopia", "Cc"), who_field(look, w, Field::Cc)))
                .push(labelled(look, tr("Dold kopia", "Bcc"), who_field(look, w, Field::Bcc)))
                .spacing(8);
            if w.field != Field::To {
                rest = rest.push(suggested(look, w));
            }
            c = c.push(rest);
        }
        let subject = text_input::text_input("", w.draft.subject.as_str())
            .id(subject_id())
            .on_input(|s| say(WriteMessage::Subject(s)))
            .on_submit(|_| say(WriteMessage::Next(None)))
            .on_tab(say(WriteMessage::Next(None)))
            .width(Length::Fill);
        c = c.push(labelled(look, tr("Ämne", "Subject"), subject.into()));
        if w.agent {
            c = c.push(self.agent_field(look, w));
        }
        let above = c;
        let mut c = column::with_capacity(2).spacing(8);
        let hint = if w.busy { tr("Agenten skriver …", "The agent is writing …") } else { tr("Skriv här …", "Write here …") };
        let editor = text_editor::TextEditor::new(&w.body)
            .placeholder(hint)
            .size(15.0 * self.config.scale())
            .height(Length::Fill)
            .padding(12)
            .style(paper(look))
            // Ctrl and a comma opens the settings, and is not to write one
            .key_binding(|k| {
                let command = k.modifiers.control() && !k.modifiers.alt();
                // It is asked when another field is written in too
                let here = matches!(k.status, text_editor::Status::Focused { .. });
                let paste = say(WriteMessage::Paste);
                if let (true, false, Key::Character(c)) = (command && here, k.modifiers.shift(), &k.key) {
                    match c.to_lowercase().as_str() {
                        "b" => return Some(text_editor::Binding::Custom(say(WriteMessage::Bold))),
                        "i" => return Some(text_editor::Binding::Custom(say(WriteMessage::Italic))),
                        _ => {}
                    }
                }
                match text_editor::Binding::from_key_press(k) {
                    Some(text_editor::Binding::Insert(_)) if command => None,
                    Some(text_editor::Binding::Paste) => Some(text_editor::Binding::Custom(paste)),
                    b => b,
                }
            })
            .on_action(|a| say(WriteMessage::Body(a)));
        let rules = w.rules(self.speller.as_ref().filter(|_| self.config.spelling));
        let editor = marked(&w.body, rules, 15.0 * self.config.scale(), 12, editor.into());
        let editor = container(container(editor).height(Length::Fill).width(Length::Fill).class(look.framed(
            look.raised()[0],
            look.m,
            look.line,
            1.0,
        )))
        .padding([8, 18])
        .height(Length::Fill);
        if !w.draft.files.is_empty() {
            c = c.push(file_chips(look, &w.draft.files));
        }
        if !w.draft.quote.is_empty() {
            c = c.push(quote(look, w));
        }
        // The place of the editor among these stays the same
        let all = column::with_capacity(6)
            .push(container(top).padding([8, 10]))
            .push(container(above).padding([0, 18]))
            .push(editor)
            .push(strip(look, w))
            .push(container(c).padding([0, 18]))
            .push(self.write_foot(look, w))
            .height(Length::Fill);
        let all = container(all).class(if w.over {
            look.framed(crate::style::alpha(look.accent, 0.08), look.m, look.accent, 2.0)
        } else {
            look.plate(cosmic::iced::Color::TRANSPARENT, look.m)
        });
        cosmic::widget::dnd_destination(all, vec!["text/uri-list".into()])
            // The same every time: the one that came with the widget is new
            // whenever it is drawn, and what is held over it was given the old
            .drag_id(0x6b75_7665_7274)
            // Never as if the files were moved here: then they would be gone
            .action(DndAction::Copy)
            .preferred_action(DndAction::Copy)
            .on_enter(|_, _, _| say(WriteMessage::Over(true)))
            .on_finish(|_, data, _, _, _| say(WriteMessage::Dropped(data)))
            .into()
    }

    fn sender_field(&self, look: Look, w: &Writing) -> Element<'_, Message> {
        let Some(a) = self.account_of(w.account) else { return gap(1.0, 1.0) };
        let r = row::with_capacity(3)
            .push(dot(art::account_color(a.color), 10.0))
            .push(line(a.address_of(&w.draft.from).email).width(Length::Shrink))
            .push(tinted("pan-down-symbolic", 12, look.dim))
            .spacing(9)
            .align_y(Vertical::Center);
        let b = button::custom(r)
            .padding([7, 12])
            .class(look.colored(look.hover, look.press, look.press, look.text, look.m))
            .on_press(Message::Menu(Some(Menu::From)));
        let mut p = popover(b).on_close(Message::Menu(None)).position(popover::Position::Bottom);
        if self.menu == Some(Menu::From) {
            let mut all = vec![];
            for a in &self.accounts {
                all.push(("kuvert:mail", a.email.clone(), say(WriteMessage::From(a.id, String::new()))));
                all.extend(a.others().into_iter().map(|o| ("kuvert:mail", o.clone(), say(WriteMessage::From(a.id, o)))));
            }
            p = p.popup(menu(look, all));
        }
        p.into()
    }

    /// The agent helps with the words, and never sends them.
    fn agent_field<'a>(&'a self, look: Look, w: &'a Writing) -> Element<'a, Message> {
        let hint = if w.draft.kind == Kind::New {
            tr(
                "Vad vill du säga? Till exempel: tacka nej till mötet, föreslå nästa vecka",
                "What do you want to say? For example: decline the meeting, suggest next week",
            )
        } else {
            tr(
                "Vad vill du svara? Till exempel: ja, men först efter lunch",
                "What do you want to answer? For example: yes, but only after lunch",
            )
        };
        let field = text_input::text_input(hint, w.wish.as_str())
            .id(Id::new("wish"))
            .on_input(|s| say(WriteMessage::Wish(s)))
            .on_submit(|_| say(WriteMessage::AskAgent))
            .width(Length::Fill);
        let go = if w.busy {
            act(look, Some("media-playback-stop-symbolic"), tr("Avbryt", "Stop"), false, Some(Message::Panel(PanelMessage::Stop)))
        } else {
            act(look, Some("kuvert:agent"), tr("Skriv", "Write"), true, (!w.wish.trim().is_empty()).then(|| say(WriteMessage::AskAgent)))
        };
        let mut tones = row::with_capacity(6).spacing(4).align_y(Vertical::Center);
        for t in Tone::ALL {
            tones = tones.push(choice(look, t.words(), false, say(WriteMessage::Tone(t))));
        }
        tones = tones.push(choice(look, tr("Granska utkastet", "Check the draft"), false, say(WriteMessage::Review)));
        let like = self.config.agent_style;
        let words = tr(
            "Låt som jag: läs också upp till fem mejl som jag har skickat",
            "Sound like me: also read up to five messages that I have sent",
        );
        let mine = row::with_capacity(2)
            .push(checkbox(like).on_toggle(|on| say(WriteMessage::LikeMe(on))))
            .push(quiet(look, words))
            .spacing(9)
            .align_y(Vertical::Center);
        let c = column::with_capacity(3)
            .push(row::with_capacity(2).push(field).push(go).spacing(8).align_y(Vertical::Center))
            .push(tones.wrap())
            .push(mine)
            .spacing(8);
        container(c).padding(12).width(Length::Fill).class(look.plate(crate::style::alpha(look.accent, 0.10), look.m + 2.0)).into()
    }

    fn write_foot<'a>(&'a self, look: Look, w: &'a Writing) -> Element<'a, Message> {
        let send = act(
            look,
            Some("kuvert:sent"),
            if w.sending { tr("Skickar …", "Sending …") } else { tr("Skicka", "Send") },
            true,
            (!w.sending && !w.busy).then(|| say(WriteMessage::Send(None))),
        );
        let answer = !w.draft.answers.is_empty();
        let keys = if answer {
            tr("Ctrl+Enter, och med Skift arkiveras samtalet också", "Ctrl+Enter, and with Shift the conversation is archived too")
        } else {
            "Ctrl+Enter"
        };
        let send = cosmic::widget::tooltip(send, text::caption(keys), cosmic::widget::tooltip::Position::Top);
        let later = icon_button(
            look,
            "kuvert:snooze",
            if answer { tr("Fler sätt att skicka", "More ways to send") } else { tr("Skicka senare", "Send later") }.into(),
            self.menu == Some(Menu::Later),
            Some(Message::Menu(Some(Menu::Later))),
        );
        let mut later = popover(later).on_close(Message::Menu(None)).position(popover::Position::Top);
        if self.menu == Some(Menu::Later) {
            let archive =
                answer.then(|| (Cmd::Archive.icon(), tr("Skicka och arkivera", "Send and archive").into(), say(WriteMessage::SendArchive)));
            let times = when::later().into_iter().map(|(s, t)| ("kuvert:snooze", s, say(WriteMessage::Send(Some(t)))));
            let items = archive.into_iter().chain(times).collect();
            later = later.popup(menu(look, items));
        }
        let days = |n: u32| match (n, sv()) {
            (1, true) => "Om ingen har svarat i morgon".to_string(),
            (1, false) => "If nobody has answered tomorrow".into(),
            (7, true) => "Om ingen har svarat på en vecka".into(),
            (7, false) => "If nobody has answered in a week".into(),
            (n, true) => format!("Om ingen har svarat på {n} dagar"),
            (n, false) => format!("If nobody has answered in {n} days"),
        };
        let tip = w.draft.remind.map_or_else(|| tr("Påminn mig", "Remind me").into(), days);
        let open = self.menu == Some(Menu::Remind) || w.draft.remind.is_some();
        let remind = icon_button(look, "kuvert:bell", tip, open, Some(Message::Menu(Some(Menu::Remind))));
        let mut remind = popover(remind).on_close(Message::Menu(None)).position(popover::Position::Top);
        if self.menu == Some(Menu::Remind) {
            let mut items: Vec<_> = [1, 3, 7, 14].map(|n| ("kuvert:bell", days(n), say(WriteMessage::Remind(Some(n))))).into();
            if w.draft.remind.is_some() {
                items.push(("window-close-symbolic", tr("Ingen påminnelse", "No reminder").into(), say(WriteMessage::Remind(None))));
            }
            remind = remind.popup(menu(look, items));
        }
        let templates = icon_button(
            look,
            "kuvert:template",
            tr("Mallar", "Templates").into(),
            self.menu == Some(Menu::Templates),
            Some(Message::Menu(Some(Menu::Templates))),
        );
        let mut templates = popover(templates).on_close(Message::Menu(None)).position(popover::Position::Top);
        if self.menu == Some(Menu::Templates) {
            let mut items: Vec<_> =
                self.templates.iter().take(12).map(|t| ("kuvert:template", t.name.clone(), say(WriteMessage::Template(t.id)))).collect();
            items.push((
                "list-add-symbolic",
                tr("Spara mejlet som mall …", "Save this as a template …").into(),
                say(WriteMessage::KeepTemplate),
            ));
            templates = templates.popup(menu(look, items));
        }
        let b = |icon, tip: &'static str, m| icon_button(look, icon, tip.into(), false, Some(say(m)));
        let mut r = row::with_capacity(12).push(send).push(later).push(remind).push(gap(8.0, 1.0)).spacing(4).align_y(Vertical::Center);
        r = r.push(b("kuvert:clip", tr("Bifoga filer", "Attach files"), WriteMessage::AddFiles));
        r = r.push(letter_button(look, "B", tr("Fet  (Ctrl+B)", "Bold  (Ctrl+B)"), true, WriteMessage::Bold));
        r = r.push(letter_button(look, "I", tr("Kursiv  (Ctrl+I)", "Italic  (Ctrl+I)"), false, WriteMessage::Italic));
        r = r.push(b("open-menu-symbolic", tr("Lista", "List"), WriteMessage::List));
        r = r.push(templates);
        r = r.push(fill());
        if self.panel.installed {
            let m = say(WriteMessage::Agent);
            let help = tr("Hjälp mig skriva", "Help me write");
            r = r.push(if self.room() < 590.0 {
                icon_button(look, "kuvert:agent", help.into(), w.agent, Some(m))
            } else {
                act(look, Some("kuvert:agent"), help, false, Some(m))
            });
        }
        container(r).padding([8, 18, 14, 18]).into()
    }
}

fn letter_button<'a>(look: Look, l: &'static str, tip: &'static str, bold: bool, m: WriteMessage) -> Element<'a, Message> {
    let mut f = if bold { cosmic::font::bold() } else { cosmic::font::default() };
    if !bold {
        f.style = cosmic::iced::font::Style::Italic;
    }
    let b = button::custom(container(text::body(l).font(f)).center(18.0)).padding(7).class(look.flat(false, look.m)).on_press(say(m));
    cosmic::widget::tooltip(b, text::caption(tip), cosmic::widget::tooltip::Position::Bottom).into()
}

fn labelled<'a>(look: Look, label: &'static str, e: Element<'a, Message>) -> Element<'a, Message> {
    let label = small(label).size(13.0).width(82.0).class(color(look.dim));
    row::with_capacity(2).push(label).push(e).spacing(4).align_y(Vertical::Center).into()
}

fn who_field(_: Look, w: &Writing, f: Field) -> Element<'_, Message> {
    let (value, id) = match f {
        Field::To => (&w.draft.to, to_id()),
        Field::Cc => (&w.draft.cc, Id::new("Cc")),
        Field::Bcc => (&w.draft.bcc, Id::new("Bcc")),
    };
    let first = w.field == f && !w.suggested.is_empty();
    let mut t = text_input::text_input("", value.as_str())
        .id(id)
        .on_input(move |s| say(WriteMessage::Who(f, s)))
        .on_tab(say(WriteMessage::Next(Some(f))))
        .width(Length::Fill);
    // The first of the suggested is taken with Enter
    t = t.on_submit(move |_| say(if first { WriteMessage::Take(0) } else { WriteMessage::Next(Some(f)) }));
    t.into()
}

/// "Bo, Eva and Nora"
pub fn who(all: &[Address]) -> String {
    all.iter().map(|a| a.short().to_string()).collect::<Vec<_>>().join(", ")
}

fn suggested(look: Look, w: &Writing) -> Element<'_, Message> {
    if w.suggested.is_empty() {
        return gap(1.0, 0.0);
    }
    let mut c = column::with_capacity(w.suggested.len()).spacing(1);
    for (i, h) in w.suggested.iter().enumerate() {
        let (name, more, face) = match h {
            Hint::One(a) => (a.short().to_string(), a.email.clone(), art::face(look, &a.name, &a.email, 26.0)),
            Hint::Group(name, all) => {
                (name.clone(), who(all), container(tinted("kuvert:people", 18, look.accent_text)).center(26.0).into())
            }
        };
        let names = row::with_capacity(2)
            .push(line(name).font(cosmic::font::semibold()).width(Length::Shrink))
            .push(small(more).class(color(look.dim)).width(Length::Fill))
            .spacing(9)
            .align_y(Vertical::Center);
        let r = row::with_capacity(2).push(face).push(names).spacing(10).align_y(Vertical::Center);
        c = c.push(
            button::custom(r).padding([5, 10]).width(Length::Fill).class(look.flat(i == 0, look.s)).on_press(say(WriteMessage::Take(i))),
        );
    }
    row::with_capacity(2).push(gap(86.0, 1.0)).push(container(c).padding(5).width(Length::Fill).class(look.floating(look.m))).into()
}

fn file_chips<'a>(look: Look, all: &'a [PathBuf]) -> Element<'a, Message> {
    let mut r = row::with_capacity(all.len()).spacing(6);
    let mut total = 0;
    for (i, p) in all.iter().enumerate() {
        let bytes = std::fs::metadata(p).ok().map(|m| m.len());
        total += bytes.unwrap_or(0);
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let ink = if bytes.is_none() { look.danger } else { look.dim };
        let words = bytes.map_or_else(|| tr("finns inte", "is not there").to_string(), size);
        let e = row::with_capacity(4)
            .push(tinted("kuvert:clip", 15, look.dim))
            .push(container(line(name).width(Length::Shrink)).max_width(240.0))
            .push(small(words).width(Length::Shrink).class(color(ink)))
            .push(icon_button(look, "window-close-symbolic", tr("Ta bort", "Remove").into(), false, Some(say(WriteMessage::DropFile(i)))))
            .spacing(8)
            .align_y(Vertical::Center);
        r = r.push(container(e).padding([1, 2, 1, 12]).class(look.framed(look.hover, look.m, look.line, 1.0)));
    }
    let mut c = column::with_capacity(2).push(r.wrap()).spacing(6);
    if total > compose::MAX_FILES {
        let words = if sv() {
            format!("Tillsammans {}: mer än de flesta tar emot.", size(total))
        } else {
            format!("Together {}: more than most will take.", size(total))
        };
        c = c.push(plate(look, look.warn, "dialog-warning-symbolic", words, None));
    }
    c.into()
}

fn quote(look: Look, w: &Writing) -> Element<'_, Message> {
    let head = w.draft.quote_head.lines().next().unwrap_or_default();
    let mark = if w.quote { "pan-down-symbolic" } else { "go-next-symbolic" };
    let b = row::with_capacity(2)
        .push(tinted(mark, 12, look.dim))
        .push(small(head).class(color(look.dim)).width(Length::Fill))
        .spacing(8)
        .align_y(Vertical::Center);
    let top = row::with_capacity(2)
        .push(button::custom(b).padding([5, 8]).width(Length::Fill).class(look.flat(false, look.s)).on_press(say(WriteMessage::ShowQuote)))
        .push(icon_button(
            look,
            "window-close-symbolic",
            tr("Ta inte med det", "Leave it out").into(),
            false,
            Some(say(WriteMessage::NoQuote)),
        ))
        .align_y(Vertical::Center);
    let mut c = column::with_capacity(2).push(top);
    if w.quote {
        let words = text::caption(w.draft.quote.as_str()).wrapping(Wrapping::WordOrGlyph).class(color(look.dim));
        c = c.push(container(crate::style::scroll(container(words).padding([4, 12]))).max_height(150.0));
    }
    c.into()
}

impl App {
    /// The agent has written a draft: it takes the place of the words, and
    /// what was there can come back. `named`: it was asked for a subject too.
    pub fn written_by_agent(&mut self, words: &str, named: bool) -> Task {
        let Some(account) = self.writing.as_ref().map(|w| w.account) else { return Task::none() };
        let signature = self.signature(account);
        let Some(w) = &mut self.writing else { return Task::none() };
        let old = w.body.text();
        let words = words.trim();
        let (subject, words) = if named { kuvert_core::ask::subject(words) } else { (None, words) };
        let before = Undo::Draft(w.id, w.draft.subject.clone(), old.clone());
        // Or the user has thought of one meanwhile
        if let Some(s) = subject.filter(|_| w.draft.subject.trim().is_empty()) {
            w.draft.subject = s;
        }
        // The signature stays where it was
        let end = if !signature.is_empty() && old.trim_end().ends_with(signature.trim()) && !words.ends_with(signature.trim()) {
            signature
        } else {
            String::new()
        };
        w.set_text(&format!("{words}{end}"));
        w.busy = false;
        let t = self.changed();
        if matches!(self.overlay, Some(Overlay::Palette(_))) {
            self.overlay = None;
        }
        Task::batch([t, self.toast(tr("Agenten skrev i utkastet", "The agent wrote in the draft").into(), Some(before), 12)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_being_written() {
        assert_eq!(last_part("anna"), ("", "anna"));
        assert_eq!(last_part("a@b.se, be"), ("a@b.se,", "be"));
        assert_eq!(last_part("\"Berg, Anna\" <a@b.se>, x"), ("\"Berg, Anna\" <a@b.se>,", "x"));
        assert_eq!(kuvert_core::address::parse_list("a@b.se, ").len(), 1);
    }
}
