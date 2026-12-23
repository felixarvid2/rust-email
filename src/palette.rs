//! One field for everything (Ctrl+K): what can be done, the folders, and the
//! people to write to.

use cosmic::Element;
use cosmic::iced::Length;
use cosmic::iced::alignment::Vertical;
use cosmic::iced::keyboard::key::Named;
use cosmic::widget::{Id, button, column, container, row, text_input};
use kuvert_core::ask::Task as Ask;
use kuvert_core::store::{Role, View};
use kuvert_core::{fuzzy, tr};

use crate::app::{App, Message, Overlay, Place, Task, message};
use crate::art;
use crate::cmd::Cmd;
use crate::reader::ReaderMessage;
use crate::style::{Look, color, line, small};

const SHOWN: usize = 9;

#[derive(Debug, Clone)]
pub enum PaletteMessage {
    Input(String),
    Pick(usize),
    Submit,
}

#[derive(Default)]
pub struct Palette {
    query: String,
    items: Vec<Choice>,
    selected: usize,
}

struct Choice {
    icon: &'static str,
    title: String,
    more: String,
    keys: &'static str,
    message: Message,
}

fn input_id() -> Id {
    Id::new("palette")
}

impl App {
    pub fn open_palette(&mut self) -> Task {
        self.menu = None;
        self.overlay = Some(Overlay::Palette(Palette { items: self.choices(""), ..Palette::default() }));
        text_input::focus(input_id())
    }

    fn choices(&self, query: &str) -> Vec<Choice> {
        let mut v: Vec<(i32, Choice)> = vec![];
        let mut add = |bonus: i32, c: Choice| {
            if let Some(p) = fuzzy::score(query, &c.title) {
                v.push((p + bonus, c));
            }
        };
        let target = !self.target().is_empty();
        for c in Cmd::ALL {
            let ai = c.is_agent();
            let needs = matches!(
                c,
                Cmd::Reply
                    | Cmd::ReplyAll
                    | Cmd::Forward
                    | Cmd::Archive
                    | Cmd::ToInbox
                    | Cmd::Delete
                    | Cmd::Spam
                    | Cmd::Star
                    | Cmd::Read
                    | Cmd::Unread
                    | Cmd::Snooze
                    | Cmd::MoveTo
                    | Cmd::Summary
                    | Cmd::Replies
                    | Cmd::Translate
                    | Cmd::Check
            );
            if (ai && !self.panel.installed)
                || (needs && !target)
                || (c == Cmd::Print && (self.open.is_none() || self.writing.is_some()))
                || matches!(c, Cmd::Palette | Cmd::Next | Cmd::Previous | Cmd::NextLetter | Cmd::LastLetter | Cmd::Back)
            {
                continue;
            }
            let bonus = if needs { 6 } else { 4 };
            add(bonus, Choice { icon: c.icon(), title: c.title().into(), more: String::new(), keys: c.keys().0, message: Message::Do(c) });
        }
        for f in self.folders.iter().filter(|f| f.role == Role::Other) {
            let more = self.account_of(f.account).map(|a| a.email.clone()).unwrap_or_default();
            add(
                2,
                Choice {
                    icon: "folder-symbolic",
                    title: f.title.clone(),
                    more,
                    keys: "",
                    message: Message::Go(Place::Mail(View::Folder(f.id))),
                },
            );
        }
        for s in &self.searches {
            let c = Choice {
                icon: "system-search-symbolic",
                title: s.name.clone(),
                more: s.body.clone(),
                keys: "",
                message: Message::Find(s.body.clone()),
            };
            add(3, c);
        }
        v.sort_by_key(|(p, _)| std::cmp::Reverse(*p));
        let mut v: Vec<Choice> = v.into_iter().map(|(_, c)| c).collect();
        let q = query.trim();
        if q.chars().count() > 1 {
            v.truncate(6);
            // Those that have been written to or from
            let people = self.post.as_ref().and_then(|p| p.store.people(q, 3).ok()).unwrap_or_default();
            for a in people {
                v.push(Choice {
                    icon: "kuvert:write",
                    title: if a.name.is_empty() { a.email.clone() } else { a.name.clone() },
                    more: a.email.clone(),
                    keys: "",
                    message: Message::Reader(ReaderMessage::WriteTo(a.full())),
                });
            }
            v.push(Choice {
                icon: "system-search-symbolic",
                title: format!("{} ”{q}”", tr("Sök efter", "Search for")),
                more: String::new(),
                keys: "",
                message: Message::Find(q.into()),
            });
            if self.panel.installed {
                v.push(Choice {
                    icon: "kuvert:agent",
                    title: format!("{} ”{q}”", tr("Låt agenten hitta", "Let the agent find")),
                    more: String::new(),
                    keys: "",
                    message: Message::Panel(crate::panel::PanelMessage::Find(q.into())),
                });
                v.push(Choice {
                    icon: "kuvert:agent",
                    title: format!("{} ”{q}”", tr("Fråga alla mejl", "Ask all mail")),
                    more: String::new(),
                    keys: "",
                    message: Message::Panel(crate::panel::PanelMessage::Ask(Ask::Mailbox(q.into(), vec![]))),
                });
            }
        }
        v.truncate(SHOWN + 4);
        // A question is more likely to be asked than to be looked for
        if q.ends_with('?') && self.panel.installed {
            v.rotate_right(1);
        }
        v
    }

    pub fn palette_update(&mut self, m: PaletteMessage) -> Task {
        match m {
            PaletteMessage::Input(s) => {
                let items = self.choices(&s);
                self.overlay = Some(Overlay::Palette(Palette { query: s, items, selected: 0 }));
                Task::none()
            }
            PaletteMessage::Pick(i) => {
                let Some(Overlay::Palette(p)) = self.overlay.take() else { return Task::none() };
                p.items.get(i).map_or_else(Task::none, |c| message(c.message.clone()))
            }
            PaletteMessage::Submit => {
                let i = if let Some(Overlay::Palette(p)) = &self.overlay { p.selected } else { 0 };
                self.palette_update(PaletteMessage::Pick(i))
            }
        }
    }

    pub fn palette_key(&mut self, n: Named) -> Task {
        let Some(Overlay::Palette(p)) = &mut self.overlay else { return Task::none() };
        let len = p.items.len().max(1);
        match n {
            Named::ArrowDown => p.selected = (p.selected + 1) % len,
            Named::ArrowUp => p.selected = (p.selected + len - 1) % len,
            Named::Enter => return self.palette_update(PaletteMessage::Submit),
            _ => {}
        }
        Task::none()
    }

    pub fn palette_view<'a>(&'a self, p: &'a Palette) -> Element<'a, Message> {
        let look = Look::now();
        let field = text_input::text_input(tr("Vad vill du göra?", "What do you want to do?"), p.query.as_str())
            .id(input_id())
            .on_input(|s| Message::Palette(PaletteMessage::Input(s)))
            .on_submit(|_| Message::Palette(PaletteMessage::Submit))
            .width(Length::Fill);
        let mut c = column::with_capacity(p.items.len() + 1).push(container(field).padding([0, 0, 6, 0])).spacing(1);
        for (i, it) in p.items.iter().enumerate() {
            let mut r = row::with_capacity(4)
                .push(art::icon(it.icon, 18))
                .push(line(it.title.as_str()).width(Length::Shrink))
                .spacing(12)
                .align_y(Vertical::Center);
            r = r.push(small(it.more.as_str()).class(color(look.dim)).width(Length::Fill));
            if !it.keys.is_empty() {
                r = r.push(
                    container(small(it.keys).size(11.0).width(Length::Shrink).class(color(look.dim)))
                        .padding([1, 7])
                        .class(look.plate(look.hover, look.s)),
                );
            }
            c = c.push(
                button::custom(r)
                    .padding([9, 12])
                    .width(Length::Fill)
                    .class(look.flat(i == p.selected, look.m))
                    .on_press(Message::Palette(PaletteMessage::Pick(i))),
            );
        }
        container(c).padding(12).width(600.0).into()
    }
}
