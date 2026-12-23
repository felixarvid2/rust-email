//! A conversation, read as in a book: the words of the letters in the type of
//! the desktop, and nothing fetched from the network until the user says so.

use std::collections::HashMap;
use std::sync::Arc;

use cosmic::Element;
use cosmic::iced::advanced::text::Wrapping;
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::core::image::Handle;
use cosmic::iced::widget::{image, rich_text, span};
use cosmic::iced::{Color, ContentFit, Font, Length, font};
use cosmic::widget::{Id, button, column, container, mouse_area, popover, row, text, text_editor};
use kuvert_core::address::Address;
use kuvert_core::calendar::Invitation;
use kuvert_core::compose::{self, Draft};
use kuvert_core::engine::Command;
use kuvert_core::html::{self, Block, Kind, Sheet, Source, Span};
use kuvert_core::message::{self, Attachment, Auth, Body, Category};
use kuvert_core::store::{self, Role, Store};
use kuvert_core::trust::{Level, Note};
use kuvert_core::{calendar, codes, files, links, paper as words, remote, size, sv, tr, trust, when};

use crate::app::{App, Menu, Message, Place, Task, blocking, future, launch, message};
use crate::art;
use crate::cmd::Cmd;
use crate::dialogs::Dialog;
use crate::post::Job;
use crate::seek::Seek;
use crate::style::{Look, act, alpha, color, fill, gap, icon_button, line, mix, quiet, scroll, small, tinted};

/// Wider than this is hard to read.
const LINE: f32 = 780.0;
/// Of the conversation, the last ones are enough to begin with.
const MOST: usize = 60;
const MOST_UNREAD: usize = 200;
/// Bytes of the words in a file that are shown.
const MOST_WORDS: usize = 40_000;
/// So many of the files of a message are shown as pictures.
const SHOWN: usize = 12;

pub fn page_id() -> Id {
    Id::new("page")
}

pub struct Conversation {
    pub thread: i64,
    pub letters: Vec<Letter>,
    /// So many before them are not here.
    pub earlier: usize,
    /// So many are to be here, if there are.
    most: usize,
    /// One that is to be shown, though it is not the last.
    at: Option<i64>,
}

/// What is told above a conversation, also on paper.
fn how_many(n: usize, earlier: usize) -> String {
    match (earlier, sv()) {
        (0, true) => format!("{n} mejl i samtalet"),
        (0, false) => format!("{n} messages in the conversation"),
        (e, true) => format!("De {n} senaste av {} mejl i samtalet", n + e),
        (e, false) => format!("The last {n} of {} messages in the conversation", n + e),
    }
}

impl Conversation {
    pub fn new(thread: i64) -> Self {
        Self { thread, letters: vec![], earlier: 0, most: MOST, at: None }
    }

    /// To the next letter, or the one before. False when there is none.
    pub fn turn(&mut self, by: isize) -> bool {
        let now = self.at.and_then(|id| self.letters.iter().position(|l| l.m.id == id)).unwrap_or(self.letters.len().saturating_sub(1));
        let to = now.checked_add_signed(by).and_then(|i| self.letters.get(i)).map(|l| l.m.id);
        to.inspect(|id| self.look_at(*id)).is_some()
    }

    pub fn look_at(&mut self, letter: i64) {
        self.at = Some(letter);
        if let Some(l) = self.letter(letter) {
            l.open = true;
        }
    }

    /// The last one that somebody else has written, or the last one.
    pub fn answered(&self, own: &[String]) -> Option<&Letter> {
        let other = |l: &&Letter| !own.iter().any(|o| l.m.head.from.is(o));
        self.letters.iter().rev().find(other).or(self.letters.last())
    }

    fn letter(&mut self, id: i64) -> Option<&mut Letter> {
        self.letters.iter_mut().find(|l| l.m.id == id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remote {
    /// Not fetched, and the user may say yes.
    Not,
    Coming,
    Here,
}

pub struct Letter {
    pub m: store::Message,
    /// Shown in full, and not only as a line.
    pub open: bool,
    pub read: Option<Arc<Read>>,
    pub trouble: Option<String>,
    /// What is answered is shown too.
    pub quoted: bool,
    details: bool,
    remote: Remote,
    pub fetched: HashMap<String, Picture>,
    /// What the user has just answered to the invitation in it.
    coming: Option<calendar::Answer>,
    /// Its words, to mark and copy.
    select: Option<text_editor::Content<cosmic::Renderer>>,
}

impl Letter {
    fn new(m: store::Message, open: bool) -> Self {
        Self {
            m,
            open,
            read: None,
            trouble: None,
            quoted: false,
            details: false,
            remote: Remote::Not,
            fetched: HashMap::new(),
            coming: None,
            select: None,
        }
    }

    pub fn marked(&self) -> Option<String> {
        self.select.as_ref()?.selection().filter(|s| !s.trim().is_empty())
    }

    pub fn loose(id: i64, head: message::Head, read: Arc<Read>) -> Self {
        let flags = store::Flags::default();
        let m = store::Message { id, account: 0, folder: 0, role: Role::Other, uid: None, thread: id, head, flags, size: 0, snoozed: None };
        Self { read: Some(read), quoted: true, ..Self::new(m, true) }
    }
}

/// All that is known of a message once its words are here.
#[derive(Debug)]
pub struct Read {
    /// To be typed in somewhere.
    code: Option<String>,
    pub body: Body,
    pub notes: Vec<Note>,
    /// Its first words, for when it is folded.
    preview: String,
    /// What the user has answered to the invitation in it.
    coming: Option<calendar::Answer>,
    /// Those that came with it, by the number of their block.
    pictures: HashMap<usize, Picture>,
    /// Files that are pictures, by the number of the file.
    files: HashMap<usize, Picture>,
}

#[derive(Debug, Clone)]
pub struct Picture {
    pub handle: Handle,
    width: f32,
}

impl From<remote::Picture> for Picture {
    fn from(p: remote::Picture) -> Self {
        Self { width: p.width as f32, handle: Handle::from_rgba(p.width, p.height, p.rgba) }
    }
}

#[derive(Debug, Clone)]
pub struct ReadLetter {
    m: store::Message,
    read: Option<Arc<Read>>,
}

#[derive(Debug, Clone)]
pub enum ReaderMessage {
    Toggle(i64),
    Quoted(i64),
    Details(i64),
    Pictures(i64),
    PicturesAlways(i64),
    Fetched(i64, Result<Vec<(String, Picture)>, String>),
    /// Where it leads, and what it says.
    Link(String, String),
    /// A picture, large.
    Look(i64, usize),
    Looked(i64, usize, String, Option<Picture>),
    OpenFile(i64, usize),
    SaveFile(i64, usize),
    /// Shows the words in it here, without another program.
    Words(i64, usize),
    /// More of the conversation.
    Earlier,
    WordsRead(i64, usize, String, Result<String, String>),
    SaveAll(i64),
    Saved(Result<String, String>),
    Original(i64),
    Print(i64),
    /// A new message, with that one as a file.
    AsFile(i64),
    /// The same once more, to change something in it first.
    Again(i64),
    /// The whole message, as a file that every mail program can read.
    Keep(i64),
    Select(i64),
    Selecting(i64, text_editor::Action),
    Copy(String),
    Unsubscribe(i64),
    Unsubscribed(Result<(), String>),
    Answer(compose::Kind, i64),
    /// To an invitation.
    Coming(i64, calendar::Answer),
    Came(i64, calendar::Answer, Result<(), String>),
    Star(i64),
    WriteTo(String),
}

fn say(m: ReaderMessage) -> Message {
    Message::Reader(m)
}

/// `room`: how much of the memory the pictures of the conversation may take.
fn read_one(store: &Store, m: &store::Message, room: &mut usize) -> Option<Read> {
    let raw = store.body(m.id).ok().flatten()?;
    let mut r = read_raw(&raw, &m.head, &store.known(m).unwrap_or_default(), room);
    let key = r.body.invitation.as_ref().map(calendar::Invitation::key);
    r.coming = key.and_then(|k| store.replied(&k).ok().flatten()).and_then(calendar::Answer::from_number);
    Some(r)
}

/// One that is a file.
pub fn read_loose(raw: &[u8], head: &message::Head) -> Read {
    // Whom a code is from cannot be known
    Read { code: None, ..read_raw(raw, head, &trust::Known::default(), &mut { remote::MAX_ALL }) }
}

fn read_raw(raw: &[u8], head: &message::Head, known: &trust::Known, room: &mut usize) -> Read {
    let body = message::body(raw);
    let notes = trust::notes(head, known, &body.page.links(), &body.attachments);
    let mut pictures: HashMap<usize, Picture> = HashMap::new();
    // One picture can stand in many places, and is only made ready once
    let mut named: HashMap<&str, Option<Picture>> = HashMap::new();
    let mut decode = |d: &[u8]| {
        let p = if *room > 0 { remote::decode(d) } else { None }?;
        *room = room.checked_sub(p.rgba.len())?;
        Some(Picture::from(p))
    };
    for (i, b) in body.page.blocks.iter().enumerate() {
        let p = match b {
            Block::Image { source: Source::Data(d), .. } => decode(d),
            Block::Image { source: Source::Cid(c), .. } => {
                named.entry(c).or_insert_with(|| body.pictures.iter().find(|(n, _)| n == c).and_then(|(_, d)| decode(d))).clone()
            }
            _ => None,
        };
        if let Some(p) = p {
            pictures.insert(i, p);
        }
    }
    let is_picture = |a: &&Attachment| !a.inline && a.mime.starts_with("image/") && a.size < 12_000_000;
    let shown: Vec<usize> = body.attachments.iter().filter(is_picture).take(SHOWN).map(|a| a.index).collect();
    let mut files = HashMap::new();
    // A few at a time: those of a camera are large
    for few in shown.chunks(4) {
        if *room == 0 {
            break;
        }
        let got: Vec<_> = std::thread::scope(|s| {
            let all: Vec<_> = few.iter().map(|i| s.spawn(|| remote::decode(&message::attachment(raw, *i)?))).collect();
            all.into_iter().map(|t| t.join().ok().flatten()).collect()
        });
        for (i, p) in few.iter().zip(got) {
            let Some(p) = p else { continue };
            if let Some(left) = room.checked_sub(p.rgba.len()) {
                *room = left;
                files.insert(*i, Picture::from(p));
            }
        }
    }
    let preview = message::preview(&body.page);
    let false_one = notes.iter().any(|n| n.level == Level::Danger);
    let code = if false_one { None } else { codes::code_of(head, &body.page.words(false, false)) };
    Read { code, body, notes, preview, coming: None, pictures, files }
}

impl App {
    /// The open conversation on paper, or one letter of it.
    pub fn print(&mut self, only: Option<i64>) -> Task {
        let letters = self.open.as_ref().map(|c| c.letters.as_slice()).unwrap_or_default();
        let letters: Vec<&Letter> = letters.iter().filter(|l| only.is_none_or(|id| l.m.id == id)).collect();
        let Some(title) = letters.first().map(|l| l.m.head.title().to_string()) else { return Task::none() };
        let all = |v: &[Address]| v.iter().map(Address::full).collect::<Vec<_>>().join(", ");
        // What was answered stands above it already, but not what the first one
        // answers, or what somebody has sent on
        let first = letters.first().map(|l| l.m.id);
        let mut what = vec![];
        for l in &letters {
            let h = &l.m.head;
            let mut head = vec![
                (tr("Från", "From"), h.from.full()),
                (tr("Till", "To"), all(&h.to)),
                (tr("Kopia", "Cc"), all(&h.cc)),
                (tr("Datum", "Date"), when::full(h.date)),
            ];
            match &l.read {
                Some(r) => {
                    let names = r.body.attachments.iter().filter(|a| !a.inline).map(|a| a.name.as_str()).collect::<Vec<_>>();
                    head.push((tr("Bilagor", "Attachments"), names.join(", ")));
                }
                None => head.push(("", tr("Mejlet har inte hämtats.", "The message has not been fetched.").into())),
            }
            what.push((head, l.read.clone(), l.fetched.clone(), first == Some(l.m.id) || l.quoted || compose::is_forward(&h.subject)));
        }
        let earlier = self.open.as_ref().map_or(0, |c| c.earlier);
        let note = if only.is_none() && earlier > 0 { how_many(letters.len(), earlier) } else { String::new() };
        let work = move || {
            let sheets: Vec<Sheet> = what
                .into_iter()
                .map(|(head, read, fetched, quoted)| {
                    let Some(read) = read else { return Sheet { head, ..Sheet::default() } };
                    let picture = |b: &Block| {
                        let Block::Image { source, .. } = b else { return None };
                        match source {
                            Source::Data(d) => remote::as_address(d),
                            Source::Cid(c) => remote::as_address(read.body.pictures.iter().find(|(n, _)| n == c).map(|(_, d)| d)?),
                            Source::Remote(u) => match &fetched.get(u)?.handle {
                                Handle::Rgba { width, height, pixels, .. } => {
                                    let p = remote::Picture { width: *width, height: *height, rgba: pixels.to_vec() };
                                    remote::as_address(&p.png()?)
                                }
                                _ => None,
                            },
                        }
                    };
                    let pictures = read.body.page.blocks.iter().enumerate().filter_map(|(i, b)| Some((i, picture(b)?))).collect();
                    Sheet { head, page: read.body.page.clone(), pictures, quoted }
                })
                .collect();
            launch(files::temporary("mejl.html", html::printed(&title, &note, &sheets).as_bytes())?).map(|()| String::new())
        };
        blocking(work, |r| say(ReaderMessage::Saved(r)))
    }

    /// The conversation from the disk: what is not known already.
    pub fn read(&self, thread: i64) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        let here = self.open.as_ref().filter(|c| c.thread == thread);
        // Never fewer than there are already
        let (most, at) = here.map_or((MOST, None), |c| (c.most.max(c.letters.len()), c.at));
        let have: Vec<i64> = here.iter().flat_map(|c| &c.letters).filter(|l| l.read.is_some()).map(|l| l.m.id).collect();
        // Those that the server has said no to are asked for when the
        // conversation is opened again
        let failed: Vec<i64> = here.iter().flat_map(|c| &c.letters).filter(|l| l.trouble.is_some()).map(|l| l.m.id).collect();
        let work = move || {
            let mut all = post.store.thread(thread)?;
            // One that was searched for is always among them, and what is
            // not read, unless it is very much
            let place = at.and_then(|id| all.iter().position(|m| m.id == id)).unwrap_or(all.len());
            let unread = all.iter().position(|m| !m.flags.seen).unwrap_or(all.len());
            let place = place.min(unread.max(all.len().saturating_sub(MOST_UNREAD)));
            let earlier = all.len().saturating_sub(most).min(place);
            all.drain(..earlier);
            let mut v = Vec::with_capacity(all.len());
            let mut room = remote::MAX_ALL;
            // The newest first, if there is not room for all
            for m in all.into_iter().rev() {
                let read = if have.contains(&m.id) { None } else { read_one(&post.store, &m, &mut room).map(Arc::new) };
                if read.is_none() && !have.contains(&m.id) && !failed.contains(&m.id) {
                    post.job(Job::Tell(m.account, Command::Body(m.id)));
                }
                v.push(ReadLetter { m, read });
            }
            v.reverse();
            Ok((earlier, v))
        };
        blocking(work, move |r| Message::Read(thread, r))
    }

    pub fn conversation_read(&mut self, thread: i64, r: Result<(usize, Vec<ReadLetter>), String>) -> Task {
        let (earlier, all) = match r {
            Ok(v) => v,
            Err(e) => return self.say(e),
        };
        let Some(c) = self.open.as_mut().filter(|c| c.thread == thread) else { return Task::none() };
        c.earlier = earlier;
        let first = c.letters.is_empty();
        let at = c.at;
        let mut old: HashMap<i64, Letter> = std::mem::take(&mut c.letters).into_iter().map(|l| (l.m.id, l)).collect();
        let last = all.last().map(|l| l.m.id);
        let mut unread = vec![];
        for l in all {
            if !l.m.flags.seen {
                unread.push(l.m.id);
            }
            let mut n = old.remove(&l.m.id).unwrap_or_else(|| {
                let open = Some(l.m.id) == last || !l.m.flags.seen || Some(l.m.id) == c.at;
                Letter::new(l.m.clone(), open)
            });
            n.m = l.m;
            if l.read.is_some() {
                (n.read, n.trouble) = (l.read, None);
            }
            c.letters.push(n);
        }
        self.seek_again();
        let Some(c) = &mut self.open else { return Task::none() };
        let mut tasks = vec![];
        if first && at.is_some() {
            tasks.push(crate::seek::to_hit());
        }
        if !unread.is_empty()
            && let Some(post) = self.post.clone()
        {
            for l in &mut c.letters {
                l.m.flags.seen = true;
            }
            if let Some(r) = self.rows.iter_mut().find(|r| r.thread == thread) {
                r.unread = false;
            }
            let account = c.letters.last().map(|l| l.m.account);
            tasks.push(self.write_down(move || {
                post.store.mark(&unread, false, true)?;
                post.work(account);
                Ok(())
            }));
        }
        // Pictures from those that the user trusts, and that prove who they are
        let c = self.open.as_ref();
        let trusted: Vec<i64> = c
            .iter()
            .flat_map(|c| &c.letters)
            .filter(|l| l.open && l.remote == Remote::Not && l.m.head.auth == Auth::Pass && self.config.pictures_ok(&l.m.head.from.email))
            .map(|l| l.m.id)
            .collect();
        tasks.extend(trusted.into_iter().map(|id| message(say(ReaderMessage::Pictures(id)))));
        if first && let Some((kind, _)) = self.then.take_if(|(_, t)| *t == thread) {
            tasks.push(self.answer(kind, thread));
        }
        Task::batch(tasks)
    }

    #[allow(clippy::too_many_lines)]
    pub fn reader_update(&mut self, m: ReaderMessage) -> Task {
        self.menu = None;
        let post = self.post.clone();
        let Some(post) = post else { return Task::none() };
        let find = |a: &Self, id: i64| a.letter_of(id).map(|l| (l.m.clone(), l.read.clone()));
        let raw = self.loose.as_ref().map(|l| l.raw.clone());
        match m {
            ReaderMessage::Toggle(id) => {
                if let Some(l) = self.open.as_mut().and_then(|c| c.letter(id)) {
                    l.open = !l.open;
                }
                Task::none()
            }
            ReaderMessage::Quoted(id) => {
                if let Some(l) = self.open.as_mut().and_then(|c| c.letter(id)) {
                    l.quoted = !l.quoted;
                }
                self.seek_again();
                Task::none()
            }
            ReaderMessage::Details(id) => {
                if let Some(l) = self.open.as_mut().and_then(|c| c.letter(id)) {
                    l.details = !l.details;
                }
                Task::none()
            }
            ReaderMessage::PicturesAlways(id) => {
                let Some((m, _)) = find(self, id) else { return Task::none() };
                let from = m.head.from.email.to_lowercase();
                if !self.config.pictures_ok(&from) {
                    self.config.pictures_from.push(from);
                }
                let t = self.save_config();
                Task::batch([t, self.reader_update(ReaderMessage::Pictures(id))])
            }
            ReaderMessage::Pictures(id) => {
                let Some(l) = self.open.as_mut().and_then(|c| c.letter(id)) else { return Task::none() };
                let Some(r) = l.read.clone().filter(|_| l.remote == Remote::Not) else { return Task::none() };
                let urls = r.body.page.remote();
                if urls.is_empty() {
                    return Task::none();
                }
                l.remote = Remote::Coming;
                future(async move {
                    let r = remote::pictures(urls).await;
                    let made = tokio::task::spawn_blocking(|| r.map(|v| v.into_iter().map(|(u, p)| (u, p.into())).collect()));
                    say(ReaderMessage::Fetched(id, made.await.unwrap_or_else(|e| Err(e.to_string()))))
                })
            }
            ReaderMessage::Fetched(id, r) => {
                let Some(l) = self.open.as_mut().and_then(|c| c.letter(id)) else { return Task::none() };
                match r {
                    Ok(v) => {
                        l.remote = Remote::Here;
                        l.fetched.extend(v);
                        Task::none()
                    }
                    Err(e) => {
                        l.remote = Remote::Not;
                        self.say(e)
                    }
                }
            }
            ReaderMessage::Link(href, words) => self.follow(&href, &words),
            ReaderMessage::Look(id, i) => {
                let Some(a) = self.file(id, i) else { return Task::none() };
                if let Some(p) = find(self, id).and_then(|(_, r)| r?.files.get(&i).cloned()) {
                    return self.ask(Dialog::Picture(id, i, a.name, p));
                }
                let make = move || file_of(&post.store, raw.as_deref(), id, i).ok().and_then(|d| remote::decode(&d)).map(Picture::from);
                blocking(make, move |p| say(ReaderMessage::Looked(id, i, a.name, p)))
            }
            // Meanwhile the user has gone on to something else
            ReaderMessage::Looked(id, i, ..) | ReaderMessage::WordsRead(id, i, ..)
                if self.overlay.is_some() || self.file(id, i).is_none() =>
            {
                Task::none()
            }
            ReaderMessage::Looked(id, i, name, Some(p)) => self.ask(Dialog::Picture(id, i, name, p)),
            ReaderMessage::Looked(id, i, _, None) => self.reader_update(ReaderMessage::OpenFile(id, i)),
            ReaderMessage::OpenFile(id, i) => {
                let Some(a) = self.file(id, i) else { return Task::none() };
                if crate::loose::is(&a.mime, &a.name) {
                    return self.open_loose(move || file_of(&post.store, raw.as_deref(), id, i));
                }
                if !files::opens(&a.name) {
                    return self.ask(Dialog::RiskyFile(id, i, files::safe_name(&a.name)));
                }
                blocking(
                    move || {
                        let p = files::temporary(&a.name, &file_of(&post.store, raw.as_deref(), id, i)?)?;
                        launch(&p).map(|()| String::new())
                    },
                    |r| say(ReaderMessage::Saved(r)),
                )
            }
            ReaderMessage::Words(id, i) => {
                let Some(a) = self.file(id, i) else { return Task::none() };
                blocking(
                    move || words::apart(&file_of(&post.store, raw.as_deref(), id, i)?),
                    move |r| say(ReaderMessage::WordsRead(id, i, a.name.clone(), r)),
                )
            }
            ReaderMessage::Earlier => {
                let Some(c) = &mut self.open else { return Task::none() };
                c.most = c.letters.len() + MOST;
                let thread = c.thread;
                self.read(thread)
            }
            ReaderMessage::WordsRead(id, i, name, Ok(mut words)) => {
                if words.is_empty() {
                    return self.say(tr(
                        "Det finns ingen text i filen. Den kan vara en bild.",
                        "There is no text in the file. It may be a picture.",
                    ));
                }
                if words.len() > MOST_WORDS {
                    words.truncate(words.floor_char_boundary(MOST_WORDS));
                    words.push_str(" […]");
                }
                self.ask(Dialog::Words(id, i, name, words))
            }
            ReaderMessage::WordsRead(.., Err(e)) => self.say(e),
            ReaderMessage::SaveFile(id, i) => self.save_files(id, self.file(id, i).into_iter().collect()),
            ReaderMessage::SaveAll(id) => {
                let Some((_, Some(r))) = find(self, id) else { return Task::none() };
                self.save_files(id, r.body.attachments.iter().filter(|a| !a.inline).cloned().collect())
            }
            ReaderMessage::Saved(Ok(s)) => {
                if s.is_empty() {
                    return Task::none();
                }
                self.say(s)
            }
            ReaderMessage::Saved(Err(e)) => self.say(e),
            ReaderMessage::Original(id) => {
                let Some((m, _)) = find(self, id) else { return Task::none() };
                let pictures = self.config.pictures_ok(&m.head.from.email) && m.head.auth == Auth::Pass;
                blocking(
                    move || {
                        let raw = post.store.body(id)?.ok_or("…")?;
                        let html = message::html_source(&raw)
                            .ok_or_else(|| tr("Mejlet är bara text.", "The message is only text.").to_string())?;
                        let page = kuvert_core::html::original(&html, m.head.title(), pictures);
                        launch(files::temporary("mejl.html", page.as_bytes())?).map(|()| String::new())
                    },
                    |r| say(ReaderMessage::Saved(r)),
                )
            }
            ReaderMessage::Print(id) => self.print(Some(id)),
            ReaderMessage::AsFile(id) => self.send_as_file(id),
            ReaderMessage::Again(id) => match find(self, id) {
                Some((m, _)) => self.send_again(id, m.account),
                None => Task::none(),
            },
            ReaderMessage::Keep(id) => {
                let Some((m, _)) = find(self, id) else { return Task::none() };
                blocking(
                    move || {
                        let raw = post.store.body(id)?.ok_or("…")?;
                        let p = files::save(&format!("{}.eml", m.head.title()), &raw)?;
                        Ok(format!("{} {}", tr("Mejlet sparades som", "The message was saved as"), p.display()))
                    },
                    |r| say(ReaderMessage::Saved(r)),
                )
            }
            ReaderMessage::Select(id) => {
                if let Some(l) = self.open.as_mut().and_then(|c| c.letter(id)) {
                    l.select = match (&l.select, &l.read) {
                        (None, Some(r)) => Some(text_editor::Content::with_text(&r.body.page.words(false, true))),
                        _ => None,
                    };
                }
                Task::none()
            }
            ReaderMessage::Selecting(id, a) => {
                // A press elsewhere is perhaps on the button that answers it
                if !a.is_edit()
                    && !matches!(a, text_editor::Action::ClearSelection)
                    && let Some(c) = self.open.as_mut().and_then(|c| c.letter(id)).and_then(|l| l.select.as_mut())
                {
                    c.perform(a);
                }
                Task::none()
            }
            ReaderMessage::Copy(s) => {
                let t = self.say(tr("Kopierat", "Copied"));
                Task::batch([cosmic::iced::clipboard::write(s), t])
            }
            ReaderMessage::Unsubscribe(id) => {
                let Some((m, _)) = find(self, id) else { return Task::none() };
                self.ask(Dialog::Unsubscribe(Box::new(m)))
            }
            ReaderMessage::Unsubscribed(r) => match r {
                Ok(()) => self.say(tr("Du är avanmäld.", "You are unsubscribed.")),
                Err(e) => self.say(e),
            },
            ReaderMessage::Answer(kind, id) => self.answer_letter(kind, id),
            ReaderMessage::Coming(id, a) => {
                let Some((m, Some(r))) = find(self, id) else { return Task::none() };
                // Pressed twice, it is still one answer
                let Some(l) = self.open.as_mut().and_then(|c| c.letter(id)).filter(|l| l.coming != Some(a)) else { return Task::none() };
                l.coming = Some(a);
                let (Some(i), Some(account)) = (r.body.invitation.clone(), self.account_of(m.account).cloned()) else {
                    return Task::none();
                };
                blocking(
                    move || {
                        let me = account.address_of(&account.reached(&m.head));
                        let d = Draft {
                            to: i.organizer.full(),
                            subject: format!("{}: {}", a.title(), i.title),
                            body: format!("{}: {}\n{}", a.title(), i.title, i.when()),
                            from: account.reached(&m.head),
                            calendar: i.reply(&me, a),
                            answers: m.head.message_id.clone(),
                            refs: m.head.refs.clone(),
                            robot: true,
                            ..Draft::default()
                        };
                        post.store.send(m.account, &d, &d.build(&me)?, when::now())?;
                        post.store.set_reply(&i.key(), a as i64)?;
                        post.work([m.account]);
                        Ok(())
                    },
                    move |r| say(ReaderMessage::Came(id, a, r)),
                )
            }
            ReaderMessage::Came(id, a, r) => match r {
                Ok(()) => {
                    if let Some(l) = self.open.as_mut().and_then(|c| c.letter(id)) {
                        l.coming = Some(a);
                    }
                    let t = self.refresh();
                    let words = tr("Svaret skickas", "The answer is on its way");
                    Task::batch([t, self.say(words)])
                }
                Err(e) => {
                    if let Some(l) = self.open.as_mut().and_then(|c| c.letter(id)) {
                        l.coming = None;
                    }
                    self.say(e)
                }
            },
            ReaderMessage::Star(id) => {
                let Some(l) = self.open.as_mut().and_then(|c| c.letter(id)) else { return Task::none() };
                l.m.flags.starred = !l.m.flags.starred;
                let (on, account) = (l.m.flags.starred, l.m.account);
                self.write_down(move || {
                    post.store.mark(&[id], true, on)?;
                    post.work([account]);
                    Ok(())
                })
            }
            ReaderMessage::WriteTo(a) => {
                let account = self.default_account();
                self.edit(account, Draft { to: a, ..Draft::default() }, None)
            }
        }
    }

    /// Straight to the place when there is nothing odd about it. Otherwise
    /// the user first sees where it leads.
    fn follow(&mut self, href: &str, words: &str) -> Task {
        let Some(u) = links::allowed(href) else {
            return self.say(tr("Kuvert öppnar inte sådana länkar.", "Kuvert does not open such links."));
        };
        if u.scheme() == "mailto" {
            return self.write_to(u.as_str());
        }
        let to = links::without_tracking(&links::unwrapped(&u).unwrap_or(u));
        let doubts = links::doubts(&to, words);
        // Nobody vouches for one that is a file
        let loose = matches!(self.dialog(), Some(Dialog::Loose));
        let odd = |n: &trust::Note| n.level == Level::Danger || n.link;
        let suspect = self
            .open
            .as_ref()
            .is_some_and(|c| c.letters.iter().any(|l| l.m.role == Role::Junk || l.read.as_ref().is_some_and(|r| r.notes.iter().any(odd))));
        if doubts.is_empty() && !suspect && !loose {
            return match launch(to.as_str()) {
                Ok(()) => Task::none(),
                Err(e) => self.say(e),
            };
        }
        self.ask(Dialog::Link(to.into(), doubts, suspect))
    }

    fn letter_of(&self, id: i64) -> Option<&Letter> {
        let loose = self.loose.as_ref().map(|l| &l.letter);
        self.open.iter().flat_map(|c| &c.letters).chain(loose).find(|l| l.m.id == id)
    }

    /// One of the files of a letter that is open, or in the list of all.
    fn file(&self, id: i64, i: usize) -> Option<Attachment> {
        let here = self.letter_of(id).and_then(|l| l.read.as_ref()?.body.attachments.iter().find(|a| a.index == i));
        let listed = || self.files.all.iter().filter(|f| f.message == id).filter_map(|f| f.file.as_ref()).find(|a| a.index == i);
        here.or_else(listed).cloned()
    }

    fn save_files(&self, id: i64, all: Vec<Attachment>) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        let raw = self.loose.as_ref().map(|l| l.raw.clone());
        blocking(
            move || {
                let mut last = std::path::PathBuf::new();
                for a in &all {
                    last = files::save(&a.name, &file_of(&post.store, raw.as_deref(), id, a.index)?)?;
                }
                let dir = last.parent().map(|p| p.display().to_string()).unwrap_or_default();
                let name = last.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                Ok(match (all.len(), sv()) {
                    (0, _) => String::new(),
                    (1, true) => format!("{name} sparades i {dir}"),
                    (1, false) => format!("{name} was saved in {dir}"),
                    (n, true) => format!("{n} filer sparades i {dir}"),
                    (n, false) => format!("{n} files were saved in {dir}"),
                })
            },
            |r| say(ReaderMessage::Saved(r)),
        )
    }

    // ── What it looks like ──────────────────────────────────────────────

    pub fn reader(&self) -> Element<'_, Message> {
        let look = Look::now();
        let Some(c) = &self.open else { return self.nothing_open(look) };
        let subject = c.letters.first().map_or("", |l| l.m.head.title());
        let head = text::title3(subject).font(cosmic::font::semibold()).wrapping(Wrapping::WordOrGlyph).width(Length::Fill);
        let mut top = column::with_capacity(2).push(head).spacing(6);
        if c.letters.len() > 1 {
            let n = c.letters.len();
            let mut line =
                row::with_capacity(2).push(small(how_many(n, c.earlier)).class(color(look.dim))).spacing(12).align_y(Vertical::Center);
            if c.earlier > 0 {
                line = line.push(act(look, None, tr("Visa fler", "Show more"), false, Some(say(ReaderMessage::Earlier))));
            }
            top = top.push(line);
        }
        let mut all = column::with_capacity(c.letters.len() + 1).push(container(top).padding([8, 6, 4, 6])).spacing(10).width(Length::Fill);
        for (i, l) in c.letters.iter().enumerate() {
            let e = if l.open { self.letter(look, l, i + 1 == c.letters.len()) } else { closed(look, l) };
            let here = c.at == Some(l.m.id) && self.seek.is_none();
            all = all.push(if here { container(e).id(crate::seek::hit_id()).into() } else { e });
        }
        let page =
            container(container(all).max_width(LINE + 80.0)).padding([4, 18, 24, 18]).align_x(Horizontal::Center).width(Length::Fill);
        column::with_capacity(4)
            .push(self.tools(look))
            .push(self.seek_view(look))
            .push(scroll(page).id(page_id()).height(Length::Fill).width(Length::Fill))
            .push(self.parked_view(look))
            .height(Length::Fill)
            .into()
    }

    /// The draft that was left to read this.
    pub fn parked_view(&self, look: Look) -> Element<'_, Message> {
        let Some(crate::app::Left { about, .. }) = &self.parked else { return gap(0.0, 0.0) };
        let words = column::with_capacity(2)
            .push(small(tr("Påbörjat utkast", "A draft you began")).class(color(look.dim)))
            .push(line(about.as_str()))
            .width(Length::Fill);
        let r = row::with_capacity(4)
            .push(tinted("edit-symbolic", 16, look.accent_text))
            .push(words)
            .push(act(look, None, tr("Fortsätt skriva", "Go on writing"), true, Some(Message::Resume)))
            .push(icon_button(look, "window-close-symbolic", tr("Göm", "Hide").into(), false, Some(Message::Unpark)))
            .spacing(10)
            .align_y(Vertical::Center);
        container(container(r).padding([8, 8, 8, 14]).class(look.floating(look.m))).padding([6, 14, 12, 14]).into()
    }

    fn nothing_open(&self, look: Look) -> Element<'_, Message> {
        let n = self.chosen.len();
        let (icon, title, more) = if n > 0 {
            let title = if sv() { format!("{n} samtal markerade") } else { format!("{n} conversations selected") };
            ("object-select-symbolic", title, "")
        } else if self.place == Place::Drafts {
            ("edit-symbolic", tr("Välj ett utkast att fortsätta på", "Choose a draft to go on with").into(), "")
        } else {
            (
                "kuvert:mail-open",
                tr("Välj ett mejl att läsa", "Choose a message to read").into(),
                tr("eller tryck Ctrl+K för allt annat", "or press Ctrl+K for everything else"),
            )
        };
        let mut c = column::with_capacity(4)
            .push(tinted(icon, 56, look.faint))
            .push(text::title4(title).class(color(look.dim)))
            .push(small(more).width(Length::Shrink).class(color(look.faint)))
            .spacing(10)
            .align_x(Horizontal::Center);
        if n > 0 {
            let mut r = row::with_capacity(5).spacing(8);
            for cmd in [Cmd::Archive, Cmd::Delete, Cmd::Read, Cmd::Star, Cmd::Snooze] {
                r = r.push(act(look, Some(cmd.icon()), cmd.title(), false, Some(Message::Do(cmd))));
            }
            c = c.push(container(r.wrap()).max_width(460.0));
        }
        container(c).center(Length::Fill).into()
    }

    /// What can be done with the conversation.
    fn tools(&self, look: Look) -> Element<'_, Message> {
        let letters = self.config.letter_keys;
        let b = |c: Cmd| icon_button(look, c.icon(), c.tip(letters), false, Some(Message::Do(c)));
        let is = |r: Role| self.place == Place::Mail(store::View::Role(r)) && self.find.is_none();
        let mut r = row::with_capacity(14).spacing(2).align_y(Vertical::Center);
        r = r.push(b(Cmd::Back));
        r = r.push(gap(6.0, 1.0));
        if is(Role::Archive) || is(Role::Trash) || self.place == Place::Mail(store::View::Snoozed) {
            r = r.push(b(Cmd::ToInbox));
        } else {
            r = r.push(b(Cmd::Archive));
        }
        r = r.push(b(Cmd::Delete));
        if is(Role::Junk) {
            r = r.push(act(look, None, tr("Inte skräppost", "Not spam"), false, Some(Message::Do(Cmd::Spam))));
        } else {
            r = r.push(b(Cmd::Spam));
        }
        r = r.push(gap(6.0, 1.0)).push(b(Cmd::Snooze)).push(b(Cmd::MoveTo)).push(b(Cmd::Unread)).push(fill());
        // The open panel has them
        if self.panel.installed && !self.panel.open {
            let ai = |c: Cmd| {
                let label = row::with_capacity(2)
                    .push(tinted(c.icon(), 16, look.accent_text))
                    .push(line(c.title()).width(Length::Shrink))
                    .spacing(7)
                    .align_y(Vertical::Center);
                button::custom(label).padding([7, 12]).class(look.flat(false, look.m)).on_press(Message::Do(c))
            };
            if self.room() > 590.0 {
                r = r.push(ai(Cmd::Summary)).push(ai(Cmd::Replies));
            } else {
                r = r.push(b(Cmd::Summary));
            }
        }
        let more = icon_button(
            look,
            "open-menu-symbolic",
            tr("Mer", "More").into(),
            self.menu == Some(Menu::More),
            Some(Message::Menu(Some(Menu::More))),
        );
        let mut more = popover(more).on_close(Message::Menu(None)).position(popover::Position::Bottom);
        if self.menu == Some(Menu::More) {
            more = more.popup(self.more(look));
        }
        container(r.push(more)).padding([8, 10]).width(Length::Fill).into()
    }

    fn more(&self, look: Look) -> Element<'_, Message> {
        let mut items: Vec<_> = [Cmd::FindHere, Cmd::Print].map(|c| (c.icon(), c.title().to_string(), Message::Do(c))).into();
        if self.panel.installed {
            for c in [Cmd::Translate, Cmd::Check] {
                items.push((c.icon(), c.title().to_string(), Message::Do(c)));
            }
        }
        let now = self.rows.iter().find(|r| self.open.as_ref().is_some_and(|c| c.thread == r.thread)).map(|r| r.category);
        for k in [Category::Main, Category::Notice, Category::News].into_iter().filter(|k| Some(*k) != now) {
            let words = if sv() { format!("Avsändaren hör till {}", k.words()) } else { format!("The sender belongs in {}", k.words()) };
            items.push((category_icon(k), words, Message::Teach(k)));
        }
        items.push((Cmd::Star.icon(), Cmd::Star.title().into(), Message::Do(Cmd::Star)));
        let muted = self.rows.iter().any(|r| r.muted && self.open.as_ref().is_some_and(|c| c.thread == r.thread));
        let mute = if muted { tr("Sluta tysta samtalet", "Unmute the conversation") } else { Cmd::Mute.title() };
        items.push((Cmd::Mute.icon(), mute.into(), Message::Do(Cmd::Mute)));
        items.push((Cmd::Block.icon(), Cmd::Block.title().into(), Message::Do(Cmd::Block)));
        menu(look, items)
    }

    fn letter<'a>(&'a self, look: Look, l: &'a Letter, last: bool) -> Element<'a, Message> {
        let (h, id) = (&l.m.head, l.m.id);
        // Who, to whom and when
        let name = line(h.from.short()).font(cosmic::font::semibold()).size(15.0).width(Length::Shrink);
        // However long it is, the address is seen beside it
        let name = container(name).max_width(340.0);
        let address = small(if h.from.name.is_empty() { "" } else { h.from.email.as_str() }).class(color(look.dim)).width(Length::Fill);
        let who = row::with_capacity(2).push(name).push(address).spacing(8).align_y(Vertical::Center);
        let own = self.own();
        let to: Vec<String> =
            h.to.iter()
                .chain(&h.cc)
                .map(|a| if own.iter().any(|o| a.is(o)) { tr("mig", "me").into() } else { a.short().to_string() })
                .collect();
        let to = format!("{} {}", tr("till", "to"), to.join(", "));
        let mark = if l.details { "pan-up-symbolic" } else { "pan-down-symbolic" };
        let to = row::with_capacity(2)
            .push(container(small(to).class(color(look.dim)).width(Length::Shrink)).max_width(420.0))
            .push(tinted(mark, 10, look.dim))
            .spacing(5)
            .align_y(Vertical::Center);
        let to = button::custom(to).padding([1, 4]).class(look.flat(false, look.s)).on_press(say(ReaderMessage::Details(id)));
        let names = column::with_capacity(2).push(who).push(to).width(Length::Fill);
        let star = icon_button(
            look,
            if l.m.flags.starred { "kuvert:starred" } else { "kuvert:star" },
            Cmd::Star.title().into(),
            false,
            Some(say(ReaderMessage::Star(id))),
        );
        let answer =
            icon_button(look, "kuvert:reply", Cmd::Reply.title().into(), false, Some(say(ReaderMessage::Answer(compose::Kind::Reply, id))));
        let open = self.menu == Some(Menu::Letter(id));
        let more = icon_button(look, "open-menu-symbolic", tr("Mer", "More").into(), open, Some(Message::Menu(Some(Menu::Letter(id)))));
        let mut more = popover(more).on_close(Message::Menu(None)).position(popover::Position::Bottom);
        if open {
            more = more.popup(letter_menu(look, l));
        }
        let date = small(when::long(h.date)).width(Length::Shrink).class(color(look.dim));
        let face = mouse_area(art::face(look, &h.from.name, &h.from.email, 40.0)).on_press(Message::Who(h.from.clone()));
        let head = row::with_capacity(6)
            .push(face.interaction(cosmic::iced::mouse::Interaction::Pointer))
            .push(gap(4.0, 1.0))
            .push(names)
            .push(date)
            .push(star)
            .push(answer)
            .push(more)
            .spacing(4)
            .align_y(Vertical::Center);
        let head = mouse_area(head).on_press(say(ReaderMessage::Toggle(id)));
        let mut c = column::with_capacity(8).push(head).spacing(14).width(Length::Fill);
        if l.details {
            c = c.push(details(look, l));
        }
        let Some(r) = &l.read else {
            let words = match &l.trouble {
                Some(e) => e.clone(),
                None => tr("Hämtar mejlet …", "Getting the message …").into(),
            };
            return card(look, c.push(quiet(look, words)));
        };
        if let Some(n) = self.notes(look, l, r) {
            c = c.push(n);
        }
        // The user's own answer is said in words below
        if let Some(i) = r.body.invitation.as_ref().filter(|i| l.m.role != Role::Sent || i.kind != calendar::Kind::Reply) {
            c = c.push(invitation(look, l, i, l.coming.or(r.coming)));
        }
        if r.body.encrypted {
            c = c.push(plate(
                look,
                look.warn,
                "system-lock-screen-symbolic",
                tr(
                    "Mejlet är krypterat av avsändaren (PGP eller S/MIME). Kuvert kan inte öppna det.",
                    "The message is encrypted by the sender (PGP or S/MIME). Kuvert cannot open it.",
                )
                .into(),
                None,
            ));
        }
        let scale = self.config.scale();
        if let Some(s) = &l.select {
            let hint = quiet(
                look,
                tr(
                    "Kopiera med Ctrl+C. Svarar du citeras bara det du har markerat.",
                    "Copy with Ctrl+C. If you answer, only what you have selected is quoted.",
                ),
            );
            let done = act(look, None, tr("Klar", "Done"), false, Some(say(ReaderMessage::Select(id))));
            let editor = text_editor::TextEditor::new(s)
                .size(15.0 * scale)
                .on_action(move |a| say(ReaderMessage::Selecting(id, a)))
                .style(paper(look));
            c = c.push(editor).push(row::with_capacity(2).push(hint).push(done).spacing(10).align_y(Vertical::Center));
        } else {
            c = c.push(page(look, l, r, scale, self.seek.as_ref()));
        }
        if r.body.page.quoted.is_some() && l.select.is_none() {
            let label =
                if l.quoted { tr("Dölj det tidigare", "Hide what came before") } else { tr("Visa det tidigare", "Show what came before") };
            let b = button::custom(
                row::with_capacity(2)
                    .push(tinted("open-menu-symbolic", 12, look.dim))
                    .push(small(label).width(Length::Shrink).class(color(look.dim)))
                    .spacing(6)
                    .align_y(Vertical::Center),
            );
            c = c.push(
                b.padding([4, 10])
                    .class(look.colored(look.hover, look.press, look.press, look.text, look.s))
                    .on_press(say(ReaderMessage::Quoted(id))),
            );
        }
        if r.body.page.cut {
            c = c.push(quiet(
                look,
                tr("Mejlet är mycket stort, och slutet visas inte.", "The message is very large, and the end is not shown."),
            ));
        }
        c = c.push_maybe(attachments(look, id, r));
        if last {
            c = c.push(answers(look, l, &own));
        }
        card(look, c)
    }

    /// What there is in one that is a file.
    pub fn loose_page<'a>(&'a self, look: Look, l: &'a Letter) -> Element<'a, Message> {
        let Some(r) = &l.read else { return gap(0.0, 0.0) };
        let mut c = column::with_capacity(4).spacing(14).width(Length::Fill);
        for n in r.notes.iter().filter(|n| n.level == Level::Danger) {
            c = c.push(plate(look, look.danger, "kuvert:danger", n.words.clone(), None));
        }
        c.push(page(look, l, r, self.config.scale(), None)).push_maybe(attachments(look, l.m.id, r)).into()
    }

    /// What Kuvert has noticed, with the most serious first; and what it has
    /// kept from being fetched.
    fn notes<'a>(&'a self, look: Look, l: &'a Letter, r: &'a Read) -> Option<Element<'a, Message>> {
        let id = l.m.id;
        let mut c = column::with_capacity(4).spacing(8).width(Length::Fill);
        let mut any = false;
        for n in r.notes.iter().filter(|n| n.level >= Level::Warn) {
            let (ink, icon) =
                if n.level == Level::Danger { (look.danger, "kuvert:danger") } else { (look.warn, "dialog-warning-symbolic") };
            c = c.push(plate(look, ink, icon, n.words.clone(), None));
            any = true;
        }
        if let Some(code) = r.code.as_ref().filter(|_| !matches!(l.m.role, Role::Sent | Role::Drafts | Role::Junk)) {
            c = c.push(code_plate(look, code));
            any = true;
        }
        let mut chips: Vec<Element<'a, Message>> = vec![];
        for n in r.notes.iter().filter(|n| n.level < Level::Warn) {
            let (ink, icon) =
                if n.level == Level::Good { (look.good, "kuvert:shield") } else { (look.dim, "document-properties-symbolic") };
            chips.push(chip(look, ink, icon, n.words.clone()));
        }
        let trackers = r.body.page.trackers.len();
        if trackers > 0 {
            let who = r.body.page.trackers.iter().map(|t| links::owner(t)).next().unwrap_or_default();
            let words = match (trackers, sv()) {
                (1, true) => format!("Spårning stoppad: {who}"),
                (1, false) => format!("Tracking stopped: {who}"),
                (n, true) => format!("{n} spårare stoppade, bland dem {who}"),
                (n, false) => format!("{n} trackers stopped, among them {who}"),
            };
            chips.push(chip(look, look.good, "kuvert:shield", words));
        }
        if l.m.head.unsubscribe.any() && l.m.role != Role::Junk {
            let b = button::custom(small(tr("Avanmäl", "Unsubscribe")).width(Length::Shrink).class(color(look.accent_text)));
            chips.push(b.padding([4, 10]).class(look.flat(false, look.s)).on_press(say(ReaderMessage::Unsubscribe(id))).into());
        }
        if !chips.is_empty() {
            c = c.push(chips.into_iter().fold(row::with_capacity(6).spacing(6), row::Row::push).wrap());
            any = true;
        }
        let n = r.body.page.remote().len();
        if n > 0 && l.remote != Remote::Here {
            let words = match (n, sv()) {
                (1, true) => "En bild på nätet hämtas inte: då ser avsändaren att du läser.".into(),
                (1, false) => "One picture on the network is not fetched: it would tell the sender that you read this.".into(),
                (n, true) => format!("{n} bilder på nätet hämtas inte: då ser avsändaren att du läser."),
                (n, false) => format!("{n} pictures on the network are not fetched: they would tell the sender that you read this."),
            };
            let mut b = row::with_capacity(2).spacing(6);
            if l.remote == Remote::Coming {
                b = b.push(quiet(look, tr("Hämtar …", "Getting …")));
            } else {
                b = b.push(act(look, None, tr("Visa bilder", "Show pictures"), false, Some(say(ReaderMessage::Pictures(id)))));
                if l.m.head.auth == Auth::Pass {
                    b = b.push(act(
                        look,
                        None,
                        tr("Alltid härifrån", "Always from here"),
                        false,
                        Some(say(ReaderMessage::PicturesAlways(id))),
                    ));
                }
            }
            c = c.push(plate(look, look.dim, "folder-pictures-symbolic", words, Some(b.into())));
            any = true;
        }
        any.then(|| c.into())
    }
}

/// `loose`: the message that is a file, if there is one.
fn file_of(store: &Store, loose: Option<&Vec<u8>>, id: i64, index: usize) -> Result<Vec<u8>, String> {
    let file = match loose.filter(|_| id == crate::loose::ID) {
        Some(raw) => message::attachment(raw, index),
        None => store.body(id)?.and_then(|r| message::attachment(&r, index)),
    };
    file.ok_or_else(|| tr("Bilagan finns inte.", "The attachment is not there.").into())
}

pub fn category_icon(k: Category) -> &'static str {
    match k {
        Category::Main => "kuvert:inbox",
        Category::Notice => "kuvert:bell",
        Category::News => "kuvert:news",
    }
}

fn card<'a>(look: Look, c: cosmic::widget::Column<'a, Message, cosmic::Theme>) -> Element<'a, Message> {
    let [ground, ..] = look.raised();
    container(c).padding([16, 18, 18, 18]).width(Length::Fill).class(look.framed(ground, look.l, look.line, 1.0)).into()
}

/// A message of which only a line is shown.
fn closed(look: Look, l: &Letter) -> Element<'_, Message> {
    let h = &l.m.head;
    let words = l.read.as_ref().map_or("", |r| r.preview.as_str());
    let r = row::with_capacity(4)
        .push(art::face(look, &h.from.name, &h.from.email, 28.0))
        .push(line(h.from.short()).font(cosmic::font::semibold()).width(150.0))
        .push(line(words).class(color(look.dim)).width(Length::Fill))
        .push(small(when::short(h.date)).width(Length::Shrink).class(color(look.dim)))
        .spacing(12)
        .align_y(Vertical::Center);
    let [ground, over, down] = look.raised();
    button::custom(r)
        .padding([10, 18])
        .width(Length::Fill)
        .class(look.colored(ground, over, down, look.text, look.l))
        .on_press(say(ReaderMessage::Toggle(l.m.id)))
        .into()
}

/// The addresses in full, which the name alone does not tell.
pub fn details(look: Look, l: &Letter) -> Element<'_, Message> {
    let h = &l.m.head;
    let mut c = column::with_capacity(5).spacing(5);
    let mut push = |label: &'static str, v: &[Address]| {
        if v.is_empty() {
            return;
        }
        let mut r = row::with_capacity(v.len()).spacing(4);
        for a in v.iter().take(40) {
            let b = button::custom(small(a.full()).width(Length::Shrink))
                .padding([2, 8])
                .class(look.colored(look.hover, look.press, look.press, look.text, look.s));
            r = r.push(b.on_press(Message::Who(a.clone())));
        }
        let label = small(label).width(70.0).class(color(look.dim));
        let c2 = std::mem::replace(&mut c, column::with_capacity(0));
        c = c2.push(row::with_capacity(2).push(label).push(container(r.wrap()).width(Length::Fill)).spacing(8));
    };
    push(tr("Från", "From"), std::slice::from_ref(&h.from));
    push(tr("Till", "To"), &h.to);
    push(tr("Kopia", "Cc"), &h.cc);
    push(tr("Svar till", "Reply to"), &h.reply_to);
    container(c).padding([10, 12]).width(Length::Fill).class(look.plate(look.hover, look.m)).into()
}

/// A few words with a colour behind them, and perhaps something to press.
pub fn plate<'a>(look: Look, ink: Color, icon: &'static str, words: String, b: Option<Element<'a, Message>>) -> Element<'a, Message> {
    let words = text::body(words).wrapping(Wrapping::WordOrGlyph).width(Length::Fill);
    let mut c = column::with_capacity(2).push(words).spacing(8).width(Length::Fill);
    if let Some(b) = b {
        c = c.push(b);
    }
    let r = row::with_capacity(2).push(tinted(icon, 18, ink)).push(c).spacing(12);
    container(r).padding([10, 14]).width(Length::Fill).class(look.plate(alpha(ink, 0.11), look.m + 2.0)).into()
}

fn code_plate<'a>(look: Look, code: &str) -> Element<'a, Message> {
    let words = column::with_capacity(2)
        .push(text::title4(code.to_string()))
        .push(quiet(
            look,
            tr("Ge aldrig koden till någon som ringer eller skriver.", "Never give the code to somebody who calls or writes."),
        ))
        .spacing(1)
        .width(Length::Fill);
    let copy =
        act(look, Some("edit-copy-symbolic"), tr("Kopiera koden", "Copy the code"), true, Some(say(ReaderMessage::Copy(code.into()))));
    let r = row::with_capacity(3).push(tinted("kuvert:shield", 18, look.accent_text)).push(words).push(copy).spacing(12);
    let r = r.align_y(Vertical::Center);
    container(r).padding([10, 14]).width(Length::Fill).class(look.plate(alpha(look.accent, 0.11), look.m + 2.0)).into()
}

fn chip<'a>(look: Look, ink: Color, icon: &'static str, words: String) -> Element<'a, Message> {
    let r = row::with_capacity(2)
        .push(tinted(icon, 14, ink))
        .push(text::caption(words).wrapping(Wrapping::WordOrGlyph).class(color(look.dim)))
        .spacing(6)
        .align_y(Vertical::Center);
    container(r).padding([4, 10]).class(look.plate(look.hover, look.s)).into()
}

pub fn menu<'a>(look: Look, items: Vec<(&'static str, String, Message)>) -> Element<'a, Message> {
    let mut c = column::with_capacity(items.len()).spacing(1);
    for (icon, words, m) in items {
        let r =
            row::with_capacity(2).push(art::icon(icon, 16)).push(line(words).width(Length::Shrink)).spacing(11).align_y(Vertical::Center);
        c = c.push(button::custom(r).padding([8, 14]).width(Length::Fill).class(look.flat(false, look.s)).on_press(m));
    }
    container(c).padding(6).width(310.0).class(look.floating(look.m + 2.0)).into()
}

fn letter_menu(look: Look, l: &Letter) -> Element<'_, Message> {
    let id = l.m.id;
    let mut v = vec![
        (Cmd::Reply.icon(), Cmd::Reply.title().to_string(), say(ReaderMessage::Answer(compose::Kind::Reply, id))),
        (Cmd::ReplyAll.icon(), Cmd::ReplyAll.title().to_string(), say(ReaderMessage::Answer(compose::Kind::ReplyAll, id))),
        (Cmd::Forward.icon(), Cmd::Forward.title().to_string(), say(ReaderMessage::Answer(compose::Kind::Forward, id))),
    ];
    if l.read.is_some() {
        if l.m.role == Role::Sent {
            v.push(("kuvert:write", tr("Skicka igen …", "Send again …").into(), say(ReaderMessage::Again(id))));
        }
        v.push(("kuvert:clip", tr("Vidarebefordra som bilaga", "Forward as a file").into(), say(ReaderMessage::AsFile(id))));
    }
    if let Some(r) = &l.read {
        v.push(("insert-text-symbolic", tr("Markera text", "Select text").into(), say(ReaderMessage::Select(id))));
        v.push((
            "edit-copy-symbolic",
            tr("Kopiera all text", "Copy all text").into(),
            say(ReaderMessage::Copy(r.body.page.words(false, true))),
        ));
        if r.body.has_html {
            v.push((
                "window-pop-out-symbolic",
                tr("Visa som avsändaren ritat det", "Show as the sender drew it").into(),
                say(ReaderMessage::Original(id)),
            ));
        }
        let from = &l.m.head.from;
        if kuvert_core::address::valid(&from.email) {
            let words = format!("{} {}", tr("Alla mejl från", "All mail from"), from.short());
            v.push(("system-search-symbolic", words, Message::Find(format!("{}:{}", tr("från", "from"), from.email))));
        }
        v.push(("document-print-symbolic", tr("Skriv ut …", "Print …").into(), say(ReaderMessage::Print(id))));
        v.push(("folder-download-symbolic", tr("Spara mejlet som fil", "Save the message as a file").into(), say(ReaderMessage::Keep(id))));
    }
    menu(look, v)
}

/// What it is about and when, and the ways to answer.
fn invitation<'a>(look: Look, l: &'a Letter, i: &'a Invitation, coming: Option<calendar::Answer>) -> Element<'a, Message> {
    use calendar::{Answer as A, Kind as K};
    let id = l.m.id;
    let gone = i.kind == K::Cancel;
    let ink = if gone { look.danger } else { look.accent_text };
    let mut c = column::with_capacity(8).spacing(5).width(Length::Fill);
    if gone {
        c = c.push(small(tr("Inställt", "Cancelled")).font(cosmic::font::semibold()).class(color(ink)));
    }
    let title = if i.title.is_empty() { tr("Utan namn", "Without a name") } else { i.title.as_str() };
    c = c.push(text::body(title).size(16).font(cosmic::font::semibold()).wrapping(Wrapping::WordOrGlyph));
    let when = [i.when(), i.again.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    for s in [when, i.place.clone()].into_iter().filter(|s| !s.is_empty()) {
        c = c.push(text::body(s).wrapping(Wrapping::WordOrGlyph));
    }
    let said = |a: Option<A>| match a {
        Some(A::Yes) => tr("kommer", "is coming"),
        Some(A::Maybe) => tr("kommer kanske", "may come"),
        Some(A::No) => tr("kommer inte", "is not coming"),
        None => tr("har inte svarat", "has not answered"),
    };
    if i.kind == K::Reply {
        for (who, a) in i.people.iter().take(5) {
            c = c.push(text::body(format!("{} {}", who.short(), said(*a))));
        }
    } else if !i.organizer.email.is_empty() {
        let n = i.people.len();
        let yes = i.people.iter().filter(|(_, a)| *a == Some(A::Yes)).count();
        let mut s = format!("{} {}", tr("Från", "From"), i.organizer.full());
        if n > 1 {
            s.push_str(&if sv() { format!(" · {n} bjudna, {yes} har tackat ja") } else { format!(" · {n} invited, {yes} accepted") });
        }
        c = c.push(small(s).class(color(look.dim)).wrapping(Wrapping::WordOrGlyph));
    }
    if i.can_answer() && l.m.role != Role::Junk && l.m.role != Role::Sent {
        if i.is_over() {
            c = c.push(quiet(look, tr("Det har redan varit.", "It is already over.")));
        } else {
            let b = |a: A, words: &'static str| act(look, None, words, coming == Some(a), Some(say(ReaderMessage::Coming(id, a))));
            c = c.push(gap(1.0, 3.0)).push(
                row::with_capacity(3)
                    .push(b(A::Yes, tr("Ja", "Yes")))
                    .push(b(A::Maybe, tr("Kanske", "Maybe")))
                    .push(b(A::No, tr("Nej", "No")))
                    .spacing(8),
            );
            // The answer goes to who the invitation says, not to who sent it
            if !i.organizer.is(&l.m.head.from.email) {
                let to = &i.organizer.email;
                c = c.push(quiet(look, if sv() { format!("Svaret går till {to}.") } else { format!("The answer goes to {to}.") }));
            }
        }
    }
    let r = row::with_capacity(2).push(tinted("kuvert:calendar", 26, ink)).push(c).spacing(14);
    container(r)
        .padding(14)
        .width(Length::Fill)
        .class(look.plate(alpha(if gone { look.danger } else { look.accent }, 0.10), look.m + 2.0))
        .into()
}

fn answers<'a>(look: Look, l: &'a Letter, own: &[String]) -> Element<'a, Message> {
    let id = l.m.id;
    let others = l.m.head.to.iter().chain(&l.m.head.cc).filter(|a| !own.iter().any(|o| a.is(o))).count();
    let b = |c: Cmd, k| act(look, Some(c.icon()), c.title(), false, Some(say(ReaderMessage::Answer(k, id))));
    let mut r = row::with_capacity(3).spacing(8).push(b(Cmd::Reply, compose::Kind::Reply));
    if others > 0 {
        r = r.push(b(Cmd::ReplyAll, compose::Kind::ReplyAll));
    }
    r.push(b(Cmd::Forward, compose::Kind::Forward)).into()
}

pub fn file_icon(a: &Attachment) -> &'static str {
    match a.mime.split('/').next().unwrap_or_default() {
        _ if files::risky(&a.name) => "dialog-warning-symbolic",
        "image" => "folder-pictures-symbolic",
        _ if crate::loose::is(&a.mime, &a.name) => "kuvert:mail",
        _ => "folder-documents-symbolic",
    }
}

fn attachments(look: Look, id: i64, r: &Read) -> Option<Element<'_, Message>> {
    let all: Vec<&Attachment> = r.body.attachments.iter().filter(|a| !a.inline).collect();
    if all.is_empty() {
        return None;
    }
    let pictures = &r.files;
    let mut r = row::with_capacity(all.len()).spacing(8);
    for a in &all {
        let names = column::with_capacity(2)
            .push(container(line(a.name.as_str()).width(Length::Shrink)).max_width(230.0))
            .push(small(size(a.size)).class(color(look.dim)).width(Length::Shrink));
        let open = row::with_capacity(2).push(art::icon(file_icon(a), 22)).push(names).spacing(10).align_y(Vertical::Center);
        let open =
            button::custom(open).padding([8, 12]).class(look.flat(false, look.m)).on_press(say(if pictures.contains_key(&a.index) {
                ReaderMessage::Look(id, a.index)
            } else {
                ReaderMessage::OpenFile(id, a.index)
            }));
        let save = icon_button(
            look,
            "folder-download-symbolic",
            tr("Spara i Hämtningar", "Save in Downloads").into(),
            false,
            Some(say(ReaderMessage::SaveFile(id, a.index))),
        );
        let mut both = row::with_capacity(3).push(open).align_y(Vertical::Center);
        if a.size <= words::LARGEST && words::readable(&a.name, &a.mime) {
            let tip = tr("Läs texten här, utan att öppna filen", "Read the text here, without opening the file");
            both = both.push(icon_button(look, "image-red-eye-symbolic", tip.into(), false, Some(say(ReaderMessage::Words(id, a.index)))));
        }
        let both = both.push(save);
        let mut one = column::with_capacity(2).push(both);
        if let Some(p) = pictures.get(&a.index) {
            let i = image(p.handle.clone()).content_fit(ContentFit::ScaleDown).width(Length::Shrink).height(Length::Shrink);
            let i = container(container(i).max_width(300.0).max_height(170.0)).padding([6, 4, 4, 8]);
            let i = mouse_area(i).on_press(say(ReaderMessage::Look(id, a.index)));
            one = one.push(i.interaction(cosmic::iced::mouse::Interaction::Pointer));
        }
        r = r.push(container(one).padding([2, 6, 2, 2]).class(look.framed(look.hover, look.m, look.line, 1.0)));
    }
    let mut c = column::with_capacity(2).push(r.wrap()).spacing(8);
    if all.len() > 1 {
        c = c.push(act(look, Some("folder-download-symbolic"), tr("Spara alla", "Save all"), false, Some(say(ReaderMessage::SaveAll(id)))));
    }
    Some(c.into())
}

/// What is written, in the desktop's own type and colours.
fn page<'a>(look: Look, l: &'a Letter, r: &'a Read, scale: f32, seek: Option<&Seek>) -> Element<'a, Message> {
    let p = &r.body.page;
    let end = if l.quoted { p.blocks.len() } else { p.quoted.unwrap_or(p.blocks.len()) };
    let mut c = column::with_capacity(end).spacing(11).width(Length::Fill);
    let mut i = 0;
    while i < end {
        let depth = quote_of(&p.blocks[i]);
        if depth == 0 {
            // What is in a list stands closer together
            let mut list = column::with_capacity(4).spacing(5).width(Length::Fill);
            let start = i;
            while i < end && matches!(&p.blocks[i], Block::Text { kind: Kind::Item(..), quote: 0, .. }) {
                list = list.push(block(look, l, r, i, scale, seek));
                i += 1;
            }
            if i > start {
                c = c.push(list);
                continue;
            }
            c = c.push(block(look, l, r, i, scale, seek));
            i += 1;
            continue;
        }
        // All that is quoted hangs together, along one line
        let mut q = column::with_capacity(4).spacing(8).width(Length::Fill);
        while i < end && (quote_of(&p.blocks[i]) > 0 || matches!(p.blocks[i], Block::Image { .. })) {
            q = q.push(block(look, l, r, i, scale, seek));
            i += 1;
        }
        // Of a fixed width, or it is made before the height is known
        let bar = container(gap(3.0, 1.0)).width(3.0).height(Length::Fill).class(look.plate(alpha(look.accent, 0.5), 1.5));
        c = c.push(row::with_capacity(2).push(bar).push(q).spacing(13).height(Length::Shrink));
    }
    if p.blocks.is_empty() {
        c = c.push(quiet(look, tr("Mejlet är tomt.", "The message is empty.")));
    }
    container(c).max_width(LINE * scale).into()
}

fn quote_of(b: &Block) -> u8 {
    if let Block::Text { quote, .. } = b { *quote } else { 0 }
}

type Link = (String, String);
type Words<'a> = cosmic::iced::advanced::text::Span<'a, Link, Font>;

fn block<'a>(look: Look, l: &'a Letter, r: &'a Read, i: usize, scale: f32, seek: Option<&Seek>) -> Element<'a, Message> {
    match &r.body.page.blocks[i] {
        Block::Rule => container(gap(1.0, 1.0)).width(Length::Fill).class(look.plate(look.line, 0.0)).into(),
        Block::Text { spans, kind: Kind::Button, .. } if seek.is_none() => {
            let at = spans.iter().position(|s| s.link.is_some()).unwrap_or(0);
            let words = html::link_words(spans, at);
            let press = spans[at].link.clone().map(|u| say(ReaderMessage::Link(u, words.clone())));
            act(look, None, words.trim().to_string(), false, press)
        }
        Block::Image { source, alt, link, width } => {
            let p = match source {
                Source::Remote(u) => l.fetched.get(u),
                _ => r.pictures.get(&i),
            };
            let Some(p) = p else {
                if alt.trim().is_empty() && link.is_none() {
                    return gap(0.0, 0.0);
                }
                // Its words, if it has any that say something
                let words = if alt.trim().is_empty() { tr("[bild]", "[picture]").to_string() } else { format!("[{}]", alt.trim()) };
                let ink = if link.is_some() { look.accent_text } else { look.faint };
                let t = text::caption(words.clone()).wrapping(Wrapping::WordOrGlyph).class(color(ink));
                return match link {
                    Some(u) => mouse_area(t)
                        .on_press(say(ReaderMessage::Link(u.clone(), words)))
                        .interaction(cosmic::iced::mouse::Interaction::Pointer)
                        .into(),
                    None => t.into(),
                };
            };
            let w = width.unwrap_or(p.width).clamp(8.0, p.width.max(8.0)).min(LINE);
            let e = image(p.handle.clone()).content_fit(ContentFit::ScaleDown).width(Length::Shrink);
            let e = container(e).max_width(w);
            match link {
                Some(u) => mouse_area(e)
                    .on_press(say(ReaderMessage::Link(u.clone(), alt.clone())))
                    .interaction(cosmic::iced::mouse::Interaction::Pointer)
                    .into(),
                None => e.into(),
            }
        }
        Block::Text { spans, kind, .. } => {
            let (size, heavy) = match kind {
                Kind::Heading(1) => (22.0, true),
                Kind::Heading(2) => (18.5, true),
                Kind::Heading(_) => (16.0, true),
                Kind::Pre => (13.0, false),
                _ => (15.0, false),
            };
            let size = size * scale;
            let hits: Vec<_> = seek.map(|s| s.in_block(l.m.id, i).collect()).unwrap_or_default();
            let here = hits.iter().any(|h| h.1);
            let mut all = Vec::with_capacity(spans.len());
            let mut before = 0;
            for i in 0..spans.len() {
                let mut made = Vec::with_capacity(1);
                let (from, to) = (before, before + spans[i].text.len());
                before = to;
                let whole = piece(look, spans, i, heavy, *kind == Kind::Pre);
                let mut at = from;
                for (h, now) in hits.iter().filter(|(h, _)| h.start < to && h.end > from) {
                    let (a, b) = (h.start.max(from), h.end.min(to));
                    if a > at {
                        made.push(part_of(&whole, &spans[i].text[at - from..a - from]));
                    }
                    let mark = if *now { look.warn } else { look.accent };
                    made.push(part_of(&whole, &spans[i].text[a - from..b - from]).background(alpha(mark, if *now { 0.55 } else { 0.3 })));
                    at = b;
                }
                if at == from {
                    made.push(whole);
                } else if at < to {
                    made.push(part_of(&whole, &spans[i].text[at - from..]));
                }
                all.push(made);
            }
            let write = |some: &[Vec<Words<'a>>], right: bool| {
                rich_text(some.concat())
                    .size(size)
                    .line_height(1.5)
                    .wrapping(Wrapping::WordOrGlyph)
                    .width(Length::Fill)
                    .align_x(if right { Horizontal::Right } else { Horizontal::Left })
                    .on_link_click(|(u, w): Link| say(ReaderMessage::Link(u, w)))
            };
            if let Kind::Row(r) = kind {
                let e = table_row(look, r, size, |c| write(&all[c.spans.clone()], c.right).into());
                return if here { container(e).id(crate::seek::hit_id()).into() } else { e };
            }
            let t = write(&all, false);
            let e: Element<'a, Message> = match kind {
                Kind::Item(mark, deep) => {
                    let mark = text::body(mark.as_str()).size(size).line_height(1.5).class(color(look.dim));
                    let left = 6.0 + 20.0 * f32::from((*deep).min(6));
                    let mark = container(mark).width(24.0 + left).padding([0.0, 0.0, 0.0, left]);
                    row::with_capacity(2).push(mark).push(t).into()
                }
                Kind::Pre => container(t).padding([10, 12]).width(Length::Fill).class(look.plate(look.hover, look.m)).into(),
                _ => t.into(),
            };
            if here { container(e).id(crate::seek::hit_id()).into() } else { e }
        }
    }
}

/// One row, with its cells below those of the row before.
fn table_row<'a>(look: Look, r: &'a html::Row, size: f32, cell: impl Fn(&html::Cell) -> Element<'a, Message>) -> Element<'a, Message> {
    let columns = r.widths.iter().filter(|w| **w > 0).count() as u16;
    let wide =
        |of: std::ops::Range<usize>| r.widths.get(of).unwrap_or_default().iter().map(|w| if *w > 0 { w + 2 } else { 0 }).sum::<u16>();
    let mut line = row::with_capacity(r.cells.len() * 2).align_y(Vertical::Top);
    let mut at = 0;
    for c in &r.cells {
        if let empty @ 1.. = wide(at..c.columns.start.max(at)) {
            line = line.push(container(gap(0.0, 0.0)).width(Length::FillPortion(empty)));
        }
        let last = wide(c.columns.end..r.widths.len()) == 0;
        let e = container(cell(c)).padding([0.0, if last { 0.0 } else { 12.0 }, 0.0, 0.0]);
        line = line.push(e.width(Length::FillPortion(wide(c.columns.clone()).max(1))));
        at = c.columns.end;
    }
    if let empty @ 1.. = wide(at..r.widths.len()) {
        line = line.push(container(gap(0.0, 0.0)).width(Length::FillPortion(empty)));
    }
    // No wider than its words need
    let most = f32::from(r.letters + columns * 2) * size * 0.56 + 12.0 * f32::from(columns);
    let mut all = column::with_capacity(2).push(line).spacing(9);
    if columns > 2 {
        all = all.push(container(gap(1.0, 1.0)).width(Length::Fill).class(look.plate(look.line, 0.0)));
    }
    container(all).max_width(most).into()
}

/// The same with fewer words.
fn part_of<'a>(s: &Words<'a>, words: &'a str) -> Words<'a> {
    let mut p = s.clone();
    p.text = words.into();
    p
}

fn piece(look: Look, all: &[Span], i: usize, heavy: bool, pre: bool) -> Words<'_> {
    let s = &all[i];
    let mut f = if pre || s.code { cosmic::font::mono() } else { cosmic::font::default() };
    if s.bold || heavy {
        f.weight = font::Weight::Semibold;
    }
    if s.italic {
        f.style = font::Style::Italic;
    }
    let mut p = span(s.text.as_str()).font(f).strikethrough(s.strike).color_maybe(s.link.as_ref().map(|_| look.accent_text));
    if let Some(u) = &s.link {
        p = p.link((u.clone(), html::link_words(all, i))).underline(true);
    }
    p
}

/// A place to write or mark in, that looks like the paper around it.
pub fn paper(look: Look) -> impl Fn(&cosmic::Theme, text_editor::Status) -> text_editor::Style + 'static {
    let marked = mix(look.card, look.accent, 0.35);
    move |_, _| text_editor::Style {
        background: Color::TRANSPARENT.into(),
        border: cosmic::iced::Border::default(),
        placeholder: look.faint,
        value: look.text,
        selection: marked,
    }
}
