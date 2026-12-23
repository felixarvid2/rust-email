//! A message that is a file: one that came with another, or lies on the disk.

use std::path::Path;
use std::sync::Arc;

use cosmic::Element;
use cosmic::iced::Length;
use cosmic::iced::alignment::Vertical;
use cosmic::widget::{column, container, row};

use kuvert_core::{message, tr, when};

use crate::app::{App, Message, Task, blocking};
use crate::dialogs::{Dialog, DialogMessage};
use crate::reader::{self, Letter, Read};
use crate::style::{Look, color, icon_button, quiet, scroll, small};

/// What it is called where others have a number from the disk.
pub const ID: i64 = i64::MIN;
const MOST: u64 = 80_000_000;

pub struct Loose {
    pub raw: Arc<Vec<u8>>,
    pub letter: Letter,
}

#[derive(Debug, Clone)]
pub struct Found {
    raw: Arc<Vec<u8>>,
    head: message::Head,
    read: Arc<Read>,
}

pub fn is(mime: &str, name: &str) -> bool {
    mime == "message/rfc822" || Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case("eml"))
}

fn found(raw: Vec<u8>) -> Result<Found, String> {
    let mut head = message::head(&raw);
    if head.from.email.is_empty() && head.subject.is_empty() && head.to.is_empty() {
        return Err(tr("Filen är inte ett mejl.", "The file is not a message.").into());
    }
    // Who has checked it is a line that anybody can write
    head.auth = message::Auth::Unknown;
    Ok(Found { read: Arc::new(reader::read_loose(&raw, &head)), raw: Arc::new(raw), head })
}

impl App {
    /// `get` finds the file, away from the window.
    pub fn open_loose(&self, get: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static) -> Task {
        blocking(move || get().and_then(found), Message::Loose)
    }

    /// A file that the desktop asks Kuvert to show.
    pub fn open_link(&mut self, link: &str) -> Task {
        let Some(p) = kuvert_core::files::dropped(link.as_bytes()).pop() else {
            return self.say(tr("Filen finns inte.", "The file is not there."));
        };
        self.open_loose(move || {
            let size = std::fs::metadata(&p).map_err(|e| e.to_string())?.len();
            if size > MOST {
                return Err(tr("Filen är för stor.", "The file is too large.").into());
            }
            std::fs::read(&p).map_err(|e| e.to_string())
        })
    }

    pub fn loose_read(&mut self, r: Result<Found, String>) -> Task {
        match r {
            Ok(f) => {
                self.loose = Some(Loose { raw: f.raw, letter: Letter::loose(ID, f.head, f.read) });
                self.ask(Dialog::Loose)
            }
            Err(e) => self.say(e),
        }
    }

    pub fn loose_view(&self, look: Look) -> Element<'_, Message> {
        let Some(l) = &self.loose else { return quiet(look, "") };
        let h = &l.letter.m.head;
        let title = cosmic::widget::text::title4(h.title()).font(cosmic::font::semibold()).width(Length::Fill);
        let close =
            icon_button(look, "window-close-symbolic", tr("Stäng", "Close").into(), false, Some(Message::Dialog(DialogMessage::Close)));
        let top = row::with_capacity(2).push(title).push(close).spacing(10).align_y(Vertical::Center);
        let mut c = column::with_capacity(6).spacing(12).width(Length::Fill);
        if h.date > 0 {
            c = c.push(small(when::full(h.date)).class(color(look.dim)));
        }
        c = c.push(reader::details(look, &l.letter));
        let words = tr(
            "Mejlet är en fil. Då går det inte att se om avsändaren är äkta.",
            "The message is a file. Whether the sender is genuine cannot be seen then.",
        );
        c = c.push(reader::plate(look, look.warn, "dialog-warning-symbolic", words.into(), None));
        c = c.push(self.loose_page(look, &l.letter));
        let c = scroll(container(c).padding([0, 14, 0, 0]));
        column::with_capacity(2).push(top).push(container(c).max_height(600.0)).spacing(8).into()
    }
}
