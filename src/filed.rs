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
/// So many are kept, and so many made at a time.
const KEPT: usize = 400;
const SOME: usize = 6;

/// A file, by its message and its place there.
type Of = (i64, usize);

#[derive(Default)]
pub struct Page {
    pub all: Vec<Filed>,
    pub sort: Sort,
    pub words: String,
    /// None for those that could not be made.
    small: HashMap<Of, Option<Handle>>,
    making: bool,
}

impl Page {
    /// Nothing is left out.
    pub fn all_again(&mut self) {
        (self.sort, self.words) = (Sort::All, String::new());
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
        let mut c = column::with_capacity(self.files.all.len() + 8).padding([0, 8, 12, 8]).spacing(2);
        let mut group = "";
        for f in &self.files.all {
            let g = when::group(f.date);
            if g != group {
                group = g;
                c = c.push(container(small(g).class(color(look.faint)).font(cosmic::font::semibold())).padding([10, 8, 4, 8]));
            }
            c = c.push(self.file_row(look, f));
        }
        self.rolling(c.into())
    }

    fn file_row<'a>(&'a self, look: Look, f: &'a Filed) -> Element<'a, Message> {
        let show = say(FilesMessage::Show(f.thread, f.message));
        let whom = if f.who.email.is_empty() { tr("(ingen mottagare)", "(no recipient)") } else { f.who.short() };
        let who = if f.sent { format!("{} {whom}", tr("Till", "To")) } else { whom.to_string() };
        let (sign, name, below, press): (Element<'_, _>, _, _, _) = match &f.file {
            Some(a) => {
                let of = (f.message, a.index);
                let made = self.files.small.get(&of).and_then(Option::as_ref);
                let sign = match made {
                    Some(h) => image(h.clone()).width(38.0).height(38.0).border_radius([look.s; 4]).into(),
                    None => crate::art::icon(file_icon(a), 22).apply(container).center(38.0).into(),
                };
                let m = if made.is_some() { ReaderMessage::Look(of.0, of.1) } else { ReaderMessage::OpenFile(of.0, of.1) };
                (sign, a.name.as_str(), format!("{} · {who}", size(a.size)), Message::Reader(m))
            }
            // Its files have names when it has been fetched
            None => (
                crate::art::icon("kuvert:clip", 22).apply(container).center(38.0).into(),
                f.subject.as_str(),
                format!("{who} · {}", tr("öppna mejlet för att hämta", "open the message to fetch")),
                show.clone(),
            ),
        };
        let first = row::with_capacity(2)
            .push(line(name).width(Length::Fill))
            .push(small(when::short(f.date)).width(Length::Shrink).class(color(look.dim)))
            .spacing(8)
            .align_y(Vertical::Center);
        let words = column::with_capacity(2).push(first).push(small(below).class(color(look.dim))).spacing(1).width(Length::Fill);
        let r = row::with_capacity(2).push(sign).push(words).spacing(10).align_y(Vertical::Center);
        let b = button::custom(r).padding([7, 8]).width(Length::Fill).class(look.flat(false, look.m)).on_press(press);
        let to = icon_button(look, "kuvert:mail-open", tr("Visa mejlet", "Show the message").into(), false, Some(show));
        row::with_capacity(2).push(b).push(to).align_y(Vertical::Center).into()
    }
}
