//! To look for words in the conversation that is open.

use std::collections::HashMap;
use std::ops::Range;

use cosmic::Element;
use cosmic::iced::advanced::widget::operation::{Operation, Outcome};
use cosmic::iced::alignment::Vertical;
use cosmic::iced::widget::scrollable::AbsoluteOffset;
use cosmic::iced::{Length, Rectangle, Vector};
use cosmic::widget::{Id, container, row, text_input};
use kuvert_core::fuzzy;
use kuvert_core::html::Block;
use kuvert_core::{sv, tr};

use crate::app::{App, Message, Task};
use crate::reader::{Conversation, page_id};
use crate::style::{Look, color, gap, icon_button, small};

/// Nobody goes through more.
const MOST: usize = 999;

#[derive(Debug, Clone)]
pub enum SeekMessage {
    Input(String),
    Step(isize),
    /// How far down the page the one that is looked at is.
    At(Option<f32>),
    Close,
}

#[derive(Default)]
pub struct Seek {
    text: String,
    /// Which message, which block of it, and where in its words.
    hits: Vec<(i64, usize, Range<usize>)>,
    of: HashMap<(i64, usize), Range<usize>>,
    at: usize,
}

fn say(m: SeekMessage) -> Message {
    Message::Seek(m)
}

fn field() -> Id {
    Id::new("seek")
}

/// The place that is looked at.
pub fn hit_id() -> Id {
    Id::new("hit")
}

impl Seek {
    /// Those in a block, and whether each is the one that is looked at.
    pub fn in_block(&self, letter: i64, block: usize) -> impl Iterator<Item = (Range<usize>, bool)> + '_ {
        let of = self.of.get(&(letter, block)).cloned().unwrap_or_default();
        of.map(|i| (self.hits[i].2.clone(), i == self.at))
    }

    fn look(&mut self, c: &Conversation) {
        self.hits.clear();
        self.of.clear();
        if self.text.trim().chars().count() < 2 {
            return;
        }
        for l in &c.letters {
            let Some(r) = &l.read else { continue };
            let page = &r.body.page;
            // What is answered is there twice, and only looked in when it shows
            let end = if l.quoted { page.blocks.len() } else { page.quoted.unwrap_or(page.blocks.len()) };
            for (i, b) in page.blocks[..end].iter().enumerate() {
                let Block::Text { spans, .. } = b else { continue };
                let words: String = spans.iter().map(|s| s.text.as_str()).collect();
                let first = self.hits.len();
                self.hits.extend(fuzzy::places(&words, self.text.trim()).into_iter().take(MOST - first).map(|p| (l.m.id, i, p)));
                if self.hits.len() > first {
                    self.of.insert((l.m.id, i), first..self.hits.len());
                }
            }
        }
    }
}

/// Where on the page something is.
#[derive(Default)]
struct Where {
    page: Option<f32>,
    hit: Option<f32>,
}

impl Operation<Option<f32>> for Where {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Option<f32>>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&hit_id()) {
            self.hit = Some(bounds.y);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        content: Rectangle,
        _: Vector,
        _: &mut dyn cosmic::iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&page_id()) {
            self.page = Some(content.y);
        }
    }

    fn finish(&self) -> Outcome<Option<f32>> {
        Outcome::Some(self.hit.zip(self.page).map(|(h, p)| h - p))
    }
}

/// Goes to the place on the page that is to be looked at, if it is there.
pub fn to_hit() -> Task {
    cosmic::iced::runtime::task::widget(Where::default()).map(|y| cosmic::Action::App(say(SeekMessage::At(y))))
}

impl App {
    pub fn seek_start(&mut self) -> Task {
        if self.seek.is_none() {
            self.seek = Some(Seek::default());
        }
        text_input::focus(field())
    }

    /// More has come of the conversation, or less of it is shown.
    pub fn seek_again(&mut self) {
        if let (Some(s), Some(c)) = (&mut self.seek, &self.open) {
            s.look(c);
            s.at = s.at.min(s.hits.len().saturating_sub(1));
        }
    }

    pub fn seek_update(&mut self, m: SeekMessage) -> Task {
        if let SeekMessage::At(y) = m {
            let Some(y) = y else { return Task::none() };
            let above = if self.seek.is_some() { 140.0 } else { 10.0 };
            return cosmic::iced::widget::operation::scroll_to(page_id(), AbsoluteOffset { x: 0.0, y: (y - above).max(0.0) });
        }
        let (Some(s), Some(c)) = (&mut self.seek, &mut self.open) else { return Task::none() };
        match m {
            SeekMessage::Input(t) => {
                s.text = t;
                s.look(c);
                // From the newest, which is the one that is read
                let last = c.letters.last().map(|l| l.m.id);
                s.at = s.hits.iter().position(|h| Some(h.0) == last).unwrap_or(0);
            }
            SeekMessage::Step(by) => {
                let n = s.hits.len();
                if n == 0 {
                    return Task::none();
                }
                s.at = (s.at + n).saturating_add_signed(by) % n;
            }
            SeekMessage::At(_) => return Task::none(),
            SeekMessage::Close => {
                self.seek = None;
                return crate::app::unfocus();
            }
        }
        let Some((id, ..)) = s.hits.get(s.at) else { return Task::none() };
        for l in c.letters.iter_mut().filter(|l| l.m.id == *id) {
            l.open = true;
        }
        to_hit()
    }

    /// The field, or nothing in its place.
    pub fn seek_view(&self, look: Look) -> Element<'_, Message> {
        let Some(s) = &self.seek else { return gap(0.0, 0.0) };
        let n = s.hits.len();
        let count = match (s.text.trim().chars().count(), n) {
            (0 | 1, _) => String::new(),
            (_, 0) => tr("Finns inte här", "Not here").into(),
            _ if sv() => format!("{} av {n}", s.at + 1),
            _ => format!("{} of {n}", s.at + 1),
        };
        let field = text_input::text_input(tr("Sök i samtalet", "Search in the conversation"), s.text.as_str())
            .id(field())
            .on_input(|t| say(SeekMessage::Input(t)))
            .on_submit(|_| say(SeekMessage::Step(1)))
            .width(Length::Fill);
        let step =
            |icon, words: &'static str, by| icon_button(look, icon, words.into(), false, (n > 0).then(|| say(SeekMessage::Step(by))));
        let r = row::with_capacity(5)
            .push(field)
            .push(small(count).width(Length::Shrink).class(color(look.dim)))
            .push(step("pan-up-symbolic", tr("Förra", "Previous"), -1))
            .push(step("pan-down-symbolic", tr("Nästa  (Enter)", "Next  (Enter)"), 1))
            .push(icon_button(
                look,
                "window-close-symbolic",
                tr("Stäng  (Esc)", "Close  (Esc)").into(),
                false,
                Some(say(SeekMessage::Close)),
            ))
            .spacing(6)
            .align_y(Vertical::Center);
        container(r).padding([0, 14, 8, 14]).into()
    }
}
