//! All the files that have come with the mail, in one list.

use std::collections::HashMap;

use cosmic::iced::Length;
use cosmic::iced::advanced::image::Handle;
use cosmic::iced::alignment::Vertical;
use cosmic::iced::widget::image;
use cosmic::widget::{Id, button, column, container, row, text_input};
use cosmic::{Apply as _, Element};

use kuvert_core::store::{Filed, Sort};
use kuvert_core::{message, remote, size, tr, when};

use crate::app::{App, Message, Place, Task, blocking};
use crate::reader::{ReaderMessage, file_icon};
use crate::style::{Look, choice, color, icon_button, line, small};

/// The side of the small pictures, in dots.
const SIDE: u32 = 96;
const ROW: f32 = 52.0;
const BETWEEN: f32 = 2.0;
/// So many are kept, and so many made at a time.
const KEPT: usize = 400;
const SOME: usize = 6;

/// A file, by its message and its place there.
type Of = (i64, usize);

fn of(f: &Filed) -> Of {
    (f.message, f.file.as_ref().map_or(0, |a| a.index))
}

#[derive(Default)]
pub struct Page {
    pub all: Vec<Filed>,
    pub sort: Sort,
    pub words: String,
    /// The one that the keys are at.
    cursor: Option<Of>,
    /// None for those that could not be made.
    small: HashMap<Of, Option<Handle>>,
    making: bool,
}

impl Page {
    /// Nothing is left out.
    pub fn all_again(&mut self) {
        (self.sort, self.words, self.cursor) = (Sort::All, String::new(), None);
    }

    fn at(&self) -> Option<usize> {
        self.cursor.and_then(|c| self.all.iter().position(|f| of(f) == c))
    }

    /// The conversation of the one that the keys are at.
    pub fn thread(&self) -> Option<i64> {
        self.at().map(|i| self.all[i].thread)
    }

    /// How far down in the list a file is.
    fn down(&self, i: usize) -> f32 {
        let mut group = "";
        let mut y = 0.0;
        for f in &self.all[..=i] {
            let g = when::group(f.date);
            if g != group {
                group = g;
                y += crate::view::HEAD + BETWEEN;
            }
            y += ROW + BETWEEN;
        }
        y - ROW - BETWEEN
    }
}

#[derive(Debug, Clone)]
pub enum FilesMessage {
    Sort(Sort),
    Words(String),
    /// The message that a file came with: which conversation, and where in it.
    Show(i64, i64),
    Small(Vec<(Of, Option<remote::Picture>)>),
}

fn say(m: FilesMessage) -> Message {
    Message::Files(m)
}

fn field() -> Id {
    Id::new("files")
}

impl App {
    pub fn files_update(&mut self, m: FilesMessage) -> Task {
        match m {
            FilesMessage::Sort(s) => {
                self.files.sort = s;
                self.turn_page()
            }
            FilesMessage::Words(w) => {
                self.files.words = w;
                self.turn_page()
            }
            FilesMessage::Show(thread, letter) => {
                self.overlay = None;
                self.open_letter(thread, letter)
            }
            FilesMessage::Small(v) => {
                self.files.making = false;
                if self.files.small.len() + v.len() > KEPT {
                    self.files.small.clear();
                }
                let made = |p: remote::Picture| Handle::from_rgba(p.width, p.height, p.rgba);
                self.files.small.extend(v.into_iter().map(|(of, p)| (of, p.map(made))));
                self.small_pictures()
            }
        }
    }

    pub fn step_file(&mut self, by: isize) -> Task {
        let page = &mut self.files;
        let Some(last) = page.all.len().checked_sub(1) else { return Task::none() };
        let to = page.at().map_or(0, |i| i.saturating_add_signed(by).min(last));
        page.cursor = Some(of(&page.all[to]));
        // The heading above the first one is worth seeing too
        let y = if to == 0 { 0.0 } else { page.down(to) };
        let height = page.down(to) - y + ROW;
        self.show_line(y, height)
    }

    /// Does what a press on the one that the keys are at would.
    pub fn open_file(&mut self) -> Task {
        match self.files.at() {
            Some(i) => self.handle(self.pressed(&self.files.all[i])),
            None => self.step_file(0),
        }
    }

    fn made(&self, f: &Filed) -> Option<&Handle> {
        self.files.small.get(&of(f)).and_then(Option::as_ref)
    }

    fn pressed(&self, f: &Filed) -> Message {
        let (letter, i) = of(f);
        match &f.file {
            Some(_) if self.made(f).is_some() => Message::Reader(ReaderMessage::Look(letter, i)),
            Some(_) => Message::Reader(ReaderMessage::OpenFile(letter, i)),
            // Its files have names when it has been fetched
            None => say(FilesMessage::Show(f.thread, f.message)),
        }
    }

    /// The next few small pictures that the list wants.
    pub fn small_pictures(&mut self) -> Task {
        let Some(post) = self.post.clone().filter(|_| self.place == Place::Files && !self.files.making) else { return Task::none() };
        let page = &self.files;
        let want: Vec<Of> = page
            .all
            .iter()
            .filter_map(|f| f.file.as_ref().filter(|a| a.mime.starts_with("image/")).map(|a| (f.message, a.index)))
            .take(KEPT - SOME)
            .filter(|of| !page.small.contains_key(of))
            .take(SOME)
            .collect();
        if want.is_empty() {
            return Task::none();
        }
        self.files.making = true;
        let make = move || {
            let one = |(id, i): Of| {
                let raw = post.store.body(id).ok().flatten()?;
                remote::thumb(&message::attachment(&raw, i)?, SIDE)
            };
            want.into_iter().map(|of| (of, one(of))).collect()
        };
        blocking(make, |v| say(FilesMessage::Small(v)))
    }

    /// What is above the list.
    pub fn files_head(&self, look: Look) -> Element<'_, Message> {
        let f = text_input::text_input(tr("Filens namn eller avsändare", "The file's name or sender"), self.files.words.as_str())
            .id(field())
            .on_input(|s| say(FilesMessage::Words(s)))
            .width(Length::Fill);
        let mut r = row::with_capacity(4).spacing(2);
        for (s, words) in [
            (Sort::All, tr("Alla", "All")),
            (Sort::Documents, tr("Dokument", "Documents")),
            (Sort::Pictures, tr("Bilder", "Pictures")),
            (Sort::Others, tr("Annat", "Other")),
        ] {
            r = r.push(choice(look, words, self.files.sort == s, say(FilesMessage::Sort(s))));
        }
        column::with_capacity(2).push(f).push(r.wrap()).spacing(8).into()
    }

    pub fn files_list(&self, look: Look) -> Element<'_, Message> {
        let mut c = column::with_capacity(self.files.all.len() + 8).padding([0, 8, 12, 8]).spacing(BETWEEN);
        let mut group = "";
        for f in &self.files.all {
            let g = when::group(f.date);
            if g != group {
                group = g;
                let words = small(g).class(color(look.faint)).font(cosmic::font::semibold());
                c = c.push(container(words).padding([10, 8, 0, 8]).height(crate::view::HEAD));
            }
            c = c.push(self.file_row(look, f));
        }
        self.rolling(c.into())
    }

    fn file_row<'a>(&'a self, look: Look, f: &'a Filed) -> Element<'a, Message> {
        let show = say(FilesMessage::Show(f.thread, f.message));
        let whom = if f.who.email.is_empty() { tr("(ingen mottagare)", "(no recipient)") } else { f.who.short() };
        let who = if f.sent { format!("{} {whom}", tr("Till", "To")) } else { whom.to_string() };
        let plain = |icon| crate::art::icon(icon, 22).apply(container).center(38.0).into();
        let (sign, name, below): (Element<'_, _>, _, _) = match &f.file {
            Some(a) => {
                let sign = match self.made(f) {
                    Some(h) => image(h.clone()).width(38.0).height(38.0).border_radius([look.s; 4]).into(),
                    None => plain(file_icon(a)),
                };
                (sign, a.name.as_str(), format!("{} · {who}", size(a.size)))
            }
            None => (
                plain("kuvert:clip"),
                f.subject.as_str(),
                format!("{who} · {}", tr("öppna mejlet för att hämta", "open the message to fetch")),
            ),
        };
        let first = row::with_capacity(2)
            .push(line(name).width(Length::Fill))
            .push(small(when::short(f.date)).width(Length::Shrink).class(color(look.dim)))
            .spacing(8)
            .align_y(Vertical::Center);
        let words = column::with_capacity(2).push(first).push(small(below).class(color(look.dim))).spacing(1).width(Length::Fill);
        let r = row::with_capacity(2).push(sign).push(words).spacing(10).align_y(Vertical::Center).height(Length::Fill);
        let b = button::custom(r)
            .padding([0, 8])
            .height(ROW)
            .width(Length::Fill)
            .class(look.row(self.files.cursor == Some(of(f))))
            .on_press(self.pressed(f));
        let to = icon_button(look, "kuvert:mail-open", tr("Visa mejlet", "Show the message").into(), false, Some(show));
        row::with_capacity(2).push(b).push(to).align_y(Vertical::Center).into()
    }
}
