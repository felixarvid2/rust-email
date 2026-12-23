//! The window: the sidebar, the list, and what goes over them.

use cosmic::Element;
use cosmic::iced::alignment::{Horizontal, Vertical};
use cosmic::iced::clipboard::dnd::DndAction;
use cosmic::iced::widget::{opaque, stack};
use cosmic::iced::{Color, Length, Vector};
use cosmic::widget::{self, button, column, container, mouse_area, row, text, text_input};
use kuvert_core::engine::State;
use kuvert_core::message::Category;
use kuvert_core::store::{Outgoing, Role, Row, Saved, View};
use kuvert_core::{query, sv, tr, when};

use crate::app::{App, INBOX, Menu, Message, Overlay, Place, find_id, list_id};
use crate::art;
use crate::cmd::Cmd;
use crate::dialogs::DialogMessage;
use crate::style::{Look, act, alpha, choice, color, dot, fill, gap, icon_button, line, mix, quiet, scroll, small, tinted};

/// Under this only one thing at a time has room.
pub const NARROW: f32 = 860.0;
/// Under this the sidebar is only shown when it is asked for.
pub const TIGHT: f32 = 1060.0;
/// From this there is room for everything beside each other.
pub const WIDE: f32 = 1440.0;
/// How high a conversation in the list is.
pub fn row_height(dense: bool) -> f32 {
    if dense { 60.0 } else { 82.0 }
}

pub const HEAD: f32 = 32.0;
const SIDEBAR: f32 = 228.0;
const PANEL: f32 = 372.0;

/// How far down in the list a conversation is.
pub fn place_of(rows: &[Row], thread: i64, height: f32) -> Option<f32> {
    let (mut y, mut group) = (0.0, "");
    for r in rows {
        let g = when::group(r.date);
        if g != group {
            group = g;
            y += HEAD;
        }
        if r.thread == thread {
            return Some(y);
        }
        y += height;
    }
    None
}

pub fn role_icon(r: Role) -> &'static str {
    match r {
        Role::Inbox => "kuvert:inbox",
        Role::Sent => "kuvert:sent",
        Role::Archive => "kuvert:archive",
        Role::Trash => "user-trash-symbolic",
        Role::Junk => "kuvert:spam",
        Role::Drafts => "edit-symbolic",
        Role::Other => "folder-symbolic",
    }
}

impl App {
    pub fn header_left(&self) -> Vec<Element<'_, Message>> {
        if self.accounts.is_empty() {
            return vec![];
        }
        let look = Look::now();
        let mut v = vec![icon_button(look, "kuvert:sidebar", Cmd::Sidebar.tip(false), false, Some(Message::Do(Cmd::Sidebar)))];
        if !self.side_shown() {
            v.push(icon_button(look, "kuvert:write", Cmd::Write.tip(self.config.letter_keys), false, Some(Message::Do(Cmd::Write))));
        }
        v
    }

    pub fn header_middle(&self) -> Vec<Element<'_, Message>> {
        if self.accounts.is_empty() {
            return vec![];
        }
        let text = self.find.as_ref().map_or("", |f| f.text.as_str());
        let width = (self.width * 0.36).clamp(150.0, 520.0);
        // Half an example helps nobody
        let hint = if width < 380.0 {
            tr("Sök", "Search")
        } else {
            tr("Sök, till exempel från:anna har:bilaga", "Search, for example from:anna has:attachment")
        };
        let look = Look::now();
        let glass = container(tinted("system-search-symbolic", 16, look.dim)).padding([0, 4, 0, 10]);
        let mut f = text_input::text_input(hint, text)
            .id(find_id())
            .style(cosmic::theme::TextInput::Search)
            .leading_icon(glass.into())
            .on_input(Message::Find)
            .on_submit(|_| Message::FindSubmit);
        if self.find.is_some() {
            // Lower than the usual ones, as the field would grow with it
            let end = button::custom(tinted("window-close-symbolic", 14, look.dim)).padding(3).class(look.flat(false, look.s));
            f = f.trailing_icon(end.on_press(Message::FindClose).into());
        }
        vec![container(f).width(width).into()]
    }

    pub fn header_right(&self) -> Vec<Element<'_, Message>> {
        if self.accounts.is_empty() {
            return vec![];
        }
        let look = Look::now();
        let mut v = vec![];
        if self.panel.installed {
            v.push(icon_button(look, "kuvert:agent", Cmd::Agent.tip(false), self.panel.open, Some(Message::Do(Cmd::Agent))));
        }
        v.push(icon_button(look, "emblem-system-symbolic", Cmd::Settings.tip(false), false, Some(Message::Do(Cmd::Settings))));
        v
    }

    pub fn window(&self) -> Element<'_, Message> {
        let look = Look::now();
        let main: Element<'_, Message> = if let Some(e) = &self.locked {
            self.locked_view(look, e)
        } else if self.post.is_none() || (self.accounts.is_empty() && self.login.is_none()) {
            container(quiet(look, tr("Öppnar mejlen …", "Opening the mail …"))).center(Length::Fill).into()
        } else if self.accounts.is_empty() {
            self.welcome(look)
        } else {
            self.panes(look)
        };
        // Each has its place, so that a field keeps the focus when a note comes
        let mut layers = vec![main, gap(0.0, 0.0), gap(0.0, 0.0)];
        if let Some(t) = &self.toast {
            let side = self.side_shown();
            layers[2] = toast_view(look, if side { 256.0 } else { 20.0 }, t);
        }
        if let Some(o) = &self.overlay {
            let (e, wide, top) = match o {
                Overlay::Palette(p) => (self.palette_view(p), 620.0, true),
                Overlay::Dialog(d) => {
                    let (e, wide) = self.dialog_view(d);
                    (e, wide, false)
                }
            };
            let close = Message::Dialog(DialogMessage::Close);
            let shade =
                container(gap(1.0, 1.0)).width(Length::Fill).height(Length::Fill).class(look.plate(alpha(Color::BLACK, 0.38), look.m));
            let shade = mouse_area(shade).on_press(close.clone()).on_right_press(close);
            let e = container(opaque(container(e).max_width(wide).class(look.floating(look.l))))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(if top { Vertical::Top } else { Vertical::Center })
                .padding(if top { [70, 16, 16, 16] } else { [16; 4] });
            layers[1] = opaque(stack![shade, e]);
        }
        container(stack(layers).width(Length::Fill).height(Length::Fill)).padding([0, 0, 8, 0]).into()
    }

    fn locked_view<'a>(&'a self, look: Look, e: &'a str) -> Element<'a, Message> {
        let c = column::with_capacity(4)
            .push(tinted("system-lock-screen-symbolic", 52, look.warn))
            .push(text::title4(tr("Mejlen gick inte att öppna", "The mail could not be opened")))
            .push(container(text::body(e).class(color(look.dim)).align_x(Horizontal::Center)).max_width(460.0))
            .push(act(look, Some("view-refresh-symbolic"), tr("Försök igen", "Try again"), true, Some(Message::TryAgain)))
            .spacing(14)
            .align_x(Horizontal::Center);
        container(c).center(Length::Fill).into()
    }

    fn list_width(&self) -> f32 {
        (self.width * 0.30).clamp(300.0, 430.0)
    }

    /// The agent takes the place of the list when there is little room, and so
    /// does the sidebar.
    fn list_shown(&self) -> bool {
        let reading = self.open.is_some() || self.writing.is_some();
        let side = self.side_shown();
        if self.narrow() {
            return (!reading || side) && !self.panel.open;
        }
        !reading || !(self.panel.open && self.width <= 1180.0 || side && self.tight())
    }

    /// How much room there is for what is read or written.
    pub fn room(&self) -> f32 {
        if self.narrow() {
            return self.width - 16.0;
        }
        let taken = [(self.side_shown(), SIDEBAR + 8.0), (self.list_shown(), self.list_width() + 8.0), (self.panel.open, PANEL + 8.0)];
        self.width - 16.0 - taken.iter().filter(|(shown, _)| *shown).map(|(_, w)| w).sum::<f32>()
    }

    fn panes<'a>(&'a self, look: Look) -> Element<'a, Message> {
        let narrow = self.narrow();
        let reading = self.open.is_some() || self.writing.is_some();
        let side = self.side_shown();
        let list = self.list_shown();
        let read = !narrow || (reading && !self.panel.open && !side);
        // Each has its own place, also when it is not shown: then what is
        // written in the others stays as it is when one comes or goes
        let pane = |e: Option<Element<'a, Message>>, first: bool, width: Length| -> Element<'a, Message> {
            let Some(e) = e else { return gap(0.0, 0.0) };
            let e = container(e).width(Length::Fill).height(Length::Fill).class(look.plate(look.card, look.l));
            container(e).width(width).padding([0, 0, 0, if first { 0 } else { 8 }]).into()
        };
        let list_width = if narrow { Length::Fill } else { Length::Fixed(self.list_width()) };
        let panel_width = if narrow { Length::Fill } else { Length::Fixed(PANEL) };
        let middle = read.then(|| if self.writing.is_some() { self.write_view(look) } else { self.reader() });
        row::with_capacity(4)
            .push(if side { self.side(look) } else { gap(0.0, 0.0) })
            .push(pane(list.then(|| self.list(look)), !side, list_width))
            .push(pane(middle, !side && !list, Length::Fill))
            .push(pane(self.panel.open.then(|| self.panel_view(look)), !side && !list && !read, panel_width))
            .height(Length::Fill)
            .into()
    }

    // ── The sidebar ─────────────────────────────────────────────────────

    fn side(&self, look: Look) -> Element<'_, Message> {
        let mut c = column::with_capacity(24).spacing(1).width(Length::Fill);
        let write = row::with_capacity(2)
            .push(art::icon("kuvert:write", 18))
            .push(text::body(Cmd::Write.title()).font(cosmic::font::semibold()))
            .spacing(10)
            .align_y(Vertical::Center);
        let write = button::custom(container(write).center_x(Length::Fill))
            .padding([11, 14])
            .width(Length::Fill)
            .class(look.colored(
                look.accent,
                mix(look.accent, look.text, 0.12),
                mix(look.accent, look.text, 0.22),
                look.on_accent,
                look.m + 2.0,
            ))
            .on_press(Message::Do(Cmd::Write));
        c = c.push(write).push(gap(1.0, 10.0));
        let n = &self.counts;
        let role = |r| Place::Mail(View::Role(r));
        let mut place = |p: Place, icon, label: &'static str, count: usize, strong: bool| {
            let on = self.place == p && self.find.is_none();
            let c2 = std::mem::replace(&mut c, column::with_capacity(0));
            let e =
                side_row(look, tinted(icon, 18, if on { look.accent_text } else { look.dim }), label, count, strong, on, Message::Go(p));
            c = c2.push(self.droppable(look, p, e));
        };
        place(INBOX, "kuvert:inbox", tr("Inkorgen", "Inbox"), n.inbox, true);
        place(Place::Mail(View::Starred), "kuvert:star", tr("Stjärnmärkt", "Starred"), 0, false);
        place(Place::Mail(View::Snoozed), "kuvert:snooze", tr("Snoozat", "Snoozed"), n.snoozed, false);
        place(role(Role::Sent), "kuvert:sent", tr("Skickat", "Sent"), 0, false);
        place(Place::Drafts, "edit-symbolic", tr("Utkast", "Drafts"), n.drafts, false);
        if n.outbox > 0 || self.place == Place::Outbox {
            place(Place::Outbox, "go-up-symbolic", tr("Utkorgen", "Outbox"), n.outbox, true);
        }
        place(Place::Files, "kuvert:clip", Cmd::Files.title(), 0, false);
        place(role(Role::Archive), "kuvert:archive", tr("Arkivet", "Archive"), 0, false);
        place(role(Role::Junk), "kuvert:spam", tr("Skräppost", "Spam"), 0, false);
        place(role(Role::Trash), "user-trash-symbolic", tr("Papperskorgen", "Trash"), 0, false);

        if !self.searches.is_empty() {
            c = c.push(gap(1.0, 14.0)).push(container(small(tr("Sökningar", "Searches")).class(color(look.faint))).padding([0, 12, 4, 12]));
        }
        for s in &self.searches {
            let on = self.kept_search().is_some_and(|k| k.id == s.id);
            let icon = tinted("system-search-symbolic", 16, if on { look.accent_text } else { look.dim });
            c = c.push(side_row(look, icon, s.name.as_str(), 0, false, on, Message::Find(s.body.clone())));
        }
        c = c.push(gap(1.0, 14.0)).push(container(small(tr("Konton", "Accounts")).class(color(look.faint))).padding([0, 12, 4, 12]));
        if self.accounts.len() > 1 {
            c = c.push(side_row(
                look,
                tinted("kuvert:mail", 18, look.dim),
                tr("Alla konton", "All accounts"),
                0,
                false,
                self.account.is_none(),
                Message::Account(None),
            ));
        }
        for a in &self.accounts {
            let state = self.states.get(&a.id);
            let on = self.account == Some(a.id) || self.accounts.len() == 1;
            let mark = container(dot(art::account_color(a.color), 11.0)).center(18.0);
            let mut names = column::with_capacity(2).push(line(a.email.as_str()).size(13.5)).width(Length::Fill);
            let closed = self.no_smtp.contains(&a.id).then(|| tr("Logga in igen för att skicka", "Log in again to send").to_string());
            if let Some(words) = closed.or_else(|| state.and_then(trouble)) {
                names = names.push(small(words).class(color(look.warn)));
            }
            let mine: Vec<_> = self.folders.iter().filter(|f| f.account == a.id && f.role == Role::Other).collect();
            let folded = self.folded.contains(&a.id);
            let pressed = match state {
                _ if self.no_smtp.contains(&a.id) => Message::Login(crate::login::LoginMessage::Again(a.id)),
                Some(State::Login(_)) => Message::Login(crate::login::LoginMessage::Again(a.id)),
                _ => Message::Account(Some(a.id)),
            };
            let b = button::custom(row::with_capacity(2).push(mark).push(names).spacing(11).align_y(Vertical::Center))
                .padding([8, 10, 8, 12])
                .width(Length::Fill)
                .class(look.flat(on && self.accounts.len() > 1, look.m))
                .on_press(pressed);
            let mut r = row::with_capacity(2).push(b).align_y(Vertical::Center);
            if !mine.is_empty() {
                let icon = if folded { "go-next-symbolic" } else { "pan-down-symbolic" };
                r = r.push(
                    button::custom(tinted(icon, 12, look.dim)).padding(8).class(look.flat(false, look.s)).on_press(Message::Fold(a.id)),
                );
            }
            c = c.push(r);
            if folded {
                continue;
            }
            for f in mine {
                let p = Place::Mail(View::Folder(f.id));
                let on = self.place == p && self.find.is_none();
                let e = side_row(
                    look,
                    tinted("folder-symbolic", 16, if on { look.accent_text } else { look.dim }),
                    f.title.as_str(),
                    f.unread,
                    true,
                    on,
                    Message::Go(p),
                );
                c = c.push(container(self.droppable(look, p, e)).padding([0, 0, 0, 16]));
            }
        }
        c = c.push(gap(1.0, 4.0)).push(side_row(
            look,
            tinted("list-add-symbolic", 18, look.dim),
            Cmd::Login.title(),
            0,
            false,
            false,
            Message::Do(Cmd::Login),
        ));
        let sync = icon_button(look, "view-refresh-symbolic", Cmd::Sync.tip(false), false, Some(Message::Do(Cmd::Sync)));
        let keys = icon_button(look, "input-keyboard-symbolic", Cmd::Keys.tip(false), false, Some(Message::Do(Cmd::Keys)));
        // Down here, as nothing is to move for something that goes by itself
        let is = |s: State| self.states.values().any(|o| *o == s);
        let now = if is(State::Busy) {
            tr("Hämtar mejl …", "Getting mail …")
        } else if is(State::Connecting) {
            tr("Ansluter …", "Connecting …")
        } else {
            ""
        };
        let foot = row::with_capacity(4)
            .push(sync)
            .push(container(small(now).class(color(look.dim))).width(Length::Fill))
            .push(keys)
            .align_y(Vertical::Center);
        let all = column::with_capacity(2).push(scroll(container(c).padding([0, 4, 0, 0])).height(Length::Fill)).push(foot).spacing(6);
        container(all).padding([4, 0, 0, 8]).width(SIDEBAR).height(Length::Fill).into()
    }

    // ── The list ────────────────────────────────────────────────────────

    /// The one that is written in the field, if it has been kept.
    fn kept_search(&self) -> Option<&kuvert_core::store::Template> {
        let text = self.find.as_ref()?.text.trim();
        self.searches.iter().find(|s| s.body == text)
    }

    fn list_title(&self) -> String {
        if self.find.is_some() {
            return self.kept_search().map_or_else(|| tr("Sökresultat", "Search results").into(), |s| s.name.clone());
        }
        match self.place {
            Place::Mail(View::Folder(id)) => self.folders.iter().find(|f| f.id == id).map(|f| f.title.clone()).unwrap_or_default(),
            INBOX => tr("Inkorgen", "Inbox").into(),
            Place::Mail(View::Role(r)) => r.words().into(),
            Place::Mail(View::Starred) => tr("Stjärnmärkt", "Starred").into(),
            Place::Mail(View::Snoozed) => tr("Snoozat", "Snoozed").into(),
            Place::Mail(View::Everywhere) => tr("Allt", "Everything").into(),
            Place::Drafts => tr("Utkast", "Drafts").into(),
            Place::Outbox => tr("Utkorgen", "Outbox").into(),
            Place::Files => Cmd::Files.title().into(),
        }
    }

    fn list(&self, look: Look) -> Element<'_, Message> {
        let mut head = column::with_capacity(4).spacing(8).padding([12, 12, 8, 16]);
        if self.chosen.is_empty() {
            let mut r = row::with_capacity(5)
                .push(text::title4(self.list_title()).font(cosmic::font::semibold()))
                .push(fill())
                .spacing(4)
                .align_y(Vertical::Center);
            if self.place == INBOX && self.find.is_none() && self.panel.installed && !self.rows.is_empty() {
                r = r.push(icon_button(look, "kuvert:agent", Cmd::Tidy.title().into(), false, Some(Message::Do(Cmd::Tidy))));
            }
            if matches!(self.place, Place::Mail(View::Role(Role::Trash | Role::Junk))) && self.find.is_none() && !self.rows.is_empty() {
                r = r.push(choice(look, tr("Töm", "Empty"), false, Message::Empty));
            }
            if self.parted() && self.tab == Category::News {
                r = r.push(icon_button(look, Cmd::Lists.icon(), Cmd::Lists.title().into(), false, Some(Message::Do(Cmd::Lists))));
            }
            if !matches!(self.place, Place::Drafts | Place::Outbox | Place::Files) || self.find.is_some() {
                r = r.push(icon_button(
                    look,
                    "kuvert:mail",
                    Cmd::OnlyUnread.title().into(),
                    self.only_unread,
                    Some(Message::OnlyUnread(!self.only_unread)),
                ));
            }
            head = head.push(r);
        } else {
            let n = self.chosen.len();
            let mut r = row::with_capacity(8).spacing(1).align_y(Vertical::Center);
            r = r.push(icon_button(look, "window-close-symbolic", tr("Avmarkera", "Deselect").into(), false, Some(Message::ChooseNone)));
            r = r.push(
                line(if sv() { format!("{n} valda") } else { format!("{n} selected") }).font(cosmic::font::semibold()).width(Length::Fill),
            );
            for c in [Cmd::Archive, Cmd::Delete, Cmd::Read, Cmd::Snooze, Cmd::MoveTo] {
                r = r.push(icon_button(look, c.icon(), c.tip(self.config.letter_keys), false, Some(Message::Do(c))));
            }
            head = head.push(r);
        }
        if self.parted() {
            let mut r = row::with_capacity(3).spacing(4);
            for k in [Category::Main, Category::Notice, Category::News] {
                r = r.push(tab(look, k, self.counts.categories[k.number() as usize], self.tab == k));
            }
            head = head.push(r);
        }
        if let Some(f) = &self.find {
            head = head.push(self.find_note(look, f));
        } else if self.place == Place::Files {
            head = head.push(self.files_head(look));
        }
        let body: Element<'_, Message> = match self.place {
            Place::Drafts if self.find.is_none() => self.saved_list(look),
            Place::Outbox if self.find.is_none() => self.outbox_list(look),
            Place::Files if self.find.is_none() && !self.files.all.is_empty() => self.files_list(look),
            _ if self.rows.is_empty() => self.empty(look),
            _ => self.mail_list(look),
        };
        let left = if self.narrow() { self.parked_view(look) } else { gap(0.0, 0.0) };
        column::with_capacity(3).push(head).push(body).push(left).height(Length::Fill).into()
    }

    fn find_note<'a>(&'a self, look: Look, f: &'a crate::app::Find) -> Element<'a, Message> {
        let words: std::borrow::Cow<'a, str> = if f.busy > 0 {
            tr("Söker på servern också …", "Searching the server too …").into()
        } else if let Some(t) = &f.trouble {
            t.as_str().into()
        } else if f.asked {
            tr("Både här och på servern.", "Both here and on the server.").into()
        } else {
            tr("I mejlen på datorn. Enter söker på servern också.", "In the mail on this computer. Enter searches the server too.").into()
        };
        let mut note = row::with_capacity(2).push(container(quiet(look, words)).width(Length::Fill)).spacing(6).align_y(Vertical::Center);
        if !f.text.trim().is_empty() {
            let (icon, tip, m) = match self.kept_search() {
                Some(s) => {
                    ("kuvert:starred", tr("Ta bort ur de sparade sökningarna", "Remove from the kept searches"), Message::DropSearch(s.id))
                }
                None => ("kuvert:star", tr("Spara sökningen i sidlisten", "Keep the search in the sidebar"), Message::KeepSearch),
            };
            note = note.push(icon_button(look, icon, tip.into(), false, Some(m)));
        }
        // What can be added to the search, for those who do not know the words
        let since = format!("{}:{}", tr("efter", "after"), when::iso_day(when::now() - 30 * 24 * 3600));
        let after = tr("efter:", "after:");
        let mut chips = row::with_capacity(6).spacing(4);
        for a in &f.people {
            let from = format!("{}:{}", tr("från", "from"), a.email);
            if let Some(begun) = query::begun(&f.text) {
                let text = format!("{}{from} ", &f.text[..f.text.len() - begun.len()]);
                chips = chips.push(chip(look, format!("{} {}", tr("Från", "From"), a.short()), false, text));
            }
        }
        for (label, start, piece) in [
            (tr("Har bilaga", "Has a file"), tr("har:bilaga", "has:attachment"), tr("har:bilaga", "has:attachment")),
            (tr("Olästa", "Unread"), tr("är:oläst", "is:unread"), tr("är:oläst", "is:unread")),
            (tr("Stjärnmärkta", "Starred"), tr("är:stjärnmärkt", "is:starred"), tr("är:stjärnmärkt", "is:starred")),
            (tr("Favoriter", "Favourites"), tr("är:favorit", "is:favourite"), tr("är:favorit", "is:favourite")),
            (tr("Senaste månaden", "The last month"), after, since.as_str()),
        ] {
            chips = chips.push(chip(look, label.into(), query::has(&f.text, start), query::toggled(&f.text, start, piece)));
        }
        let mut c = column::with_capacity(3).push(note).push(chips.wrap()).spacing(8);
        if self.panel.installed && !f.text.contains(':') && f.text.split_whitespace().count() > 1 {
            c = c.push(act(
                look,
                Some("kuvert:agent"),
                tr("Tolka som en fråga", "Read it as a question"),
                false,
                Some(Message::Panel(crate::panel::PanelMessage::Find(f.text.clone()))),
            ));
        }
        c.into()
    }

    fn empty(&self, look: Look) -> Element<'_, Message> {
        let busy = self.states.values().any(|s| matches!(s, State::Connecting | State::Busy));
        let (icon, words, more) = if !self.loaded || (busy && self.place == INBOX && self.find.is_none()) {
            ("view-refresh-symbolic", tr("Hämtar mejl …", "Getting mail …"), "")
        } else if self.find.is_some() {
            ("system-search-symbolic", tr("Inget hittades", "Nothing was found"), "")
        } else if self.place == INBOX {
            ("object-select-symbolic", tr("Allt är läst och klart", "All done"), tr("Inget mer att göra här.", "Nothing more to do here."))
        } else {
            ("kuvert:mail-open", tr("Här är det tomt", "Nothing here"), "")
        };
        let c = column::with_capacity(3)
            .push(tinted(icon, 44, look.faint))
            .push(text::body(words).class(color(look.dim)))
            .push(small(more).width(Length::Shrink).class(color(look.faint)))
            .spacing(10)
            .align_x(Horizontal::Center);
        container(c).center(Length::Fill).into()
    }

    fn mail_list(&self, look: Look) -> Element<'_, Message> {
        let mut c = column::with_capacity(self.rows.len() + 8).padding([0, 8, 12, 8]);
        let mut group = "";
        for r in &self.rows {
            let g = when::group(r.date);
            if g != group {
                group = g;
                c = c.push(container(small(g).class(color(look.faint)).font(cosmic::font::semibold())).padding([8, 8, 0, 8]).height(HEAD));
            }
            c = c.push(self.line_of(look, r));
        }
        self.rolling(c.into())
    }

    /// The list, that tells how far down it is.
    pub fn rolling<'a>(&self, c: Element<'a, Message>) -> Element<'a, Message> {
        scroll(c)
            .id(list_id())
            .on_scroll(|v| Message::Scrolled(v.absolute_offset().y, v.bounds().height, v.content_bounds().height))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn line_of<'a>(&'a self, look: Look, r: &'a Row) -> Element<'a, Message> {
        let chosen = self.chosen.contains(&r.thread);
        let open = self.open.as_ref().is_some_and(|c| c.thread == r.thread);
        let cursor = self.cursor == Some(r.thread);
        let hover = self.hover == Some(r.thread);
        // The face marks the conversation when it is pressed
        let face: Element<'a, Message> = if chosen {
            container(tinted("object-select-symbolic", 20, look.on_accent)).center(38.0).class(look.plate(look.accent, 19.0)).into()
        } else {
            art::face(look, &r.from.name, &r.from.email, 38.0)
        };
        let face = button::custom(face).padding(0).class(look.colored(
            Color::TRANSPARENT,
            Color::TRANSPARENT,
            Color::TRANSPARENT,
            look.text,
            19.0,
        ));
        let face = face.on_press(Message::Choose(r.thread));
        let weight = |e: widget::Text<'a, cosmic::Theme, cosmic::Renderer>| if r.unread { e.font(cosmic::font::bold()) } else { e };
        let mut first = row::with_capacity(5).spacing(6).align_y(Vertical::Center);
        first = first.push(weight(line(r.people.as_str())).width(Length::Fill));
        if hover && self.chosen.is_empty() {
            for c in [Cmd::Archive, Cmd::Delete, Cmd::Snooze] {
                if c == Cmd::Archive && self.place == Place::Mail(View::Role(Role::Archive)) {
                    continue;
                }
                let b =
                    button::custom(art::icon(c.icon(), 15)).padding(3).class(look.flat(false, look.s)).on_press(Message::DoTo(c, r.thread));
                first = first.push(widget::tooltip(b, text::caption(c.title()), widget::tooltip::Position::Bottom));
            }
        } else {
            if r.files {
                first = first.push(tinted("kuvert:clip", 14, look.dim));
            }
            let date = match r.snoozed {
                Some(t) => small(when::short(t)).class(color(look.warn)),
                None => small(when::short(r.date)).class(color(if r.unread { look.accent_text } else { look.dim })),
            };
            first = first.push(date.width(Length::Shrink));
        }
        let mut second = row::with_capacity(4).spacing(6).align_y(Vertical::Center);
        if r.muted {
            second = second.push(tinted("kuvert:mute", 13, look.dim));
        }
        if r.unanswered {
            second = second.push(small(tr("Inget svar än", "No answer yet")).width(Length::Shrink).class(color(look.warn)));
        }
        if r.answered {
            second = second.push(tinted("kuvert:reply", 13, look.dim));
        }
        second = second.push(
            weight(line(if r.subject.is_empty() { tr("(inget ämne)", "(no subject)") } else { r.subject.as_str() }))
                .size(13.5)
                .width(Length::Fill),
        );
        if r.count > 1 {
            second = second.push(
                container(small(r.count.to_string()).size(11.0).width(Length::Shrink)).padding([0, 6]).class(look.plate(look.press, 8.0)),
            );
        }
        if r.starred {
            second = second.push(tinted("kuvert:starred", 15, look.warn));
        }
        let dense = self.config.dense;
        let mut third = row::with_capacity(2).spacing(7).align_y(Vertical::Center);
        if self.accounts.len() > 1
            && self.account.is_none()
            && let Some(a) = self.account_of(r.account)
        {
            let mark = dot(art::account_color(a.color), 7.0);
            if dense {
                second = second.push(mark);
            } else {
                third = third.push(mark);
            }
        }
        third = third.push(small(r.preview.as_str()).size(12.5).class(color(look.dim)).width(Length::Fill));
        let words = column::with_capacity(3).push(first).push(second).push_maybe((!dense).then_some(third)).spacing(2).width(Length::Fill);
        let unread = container(gap(3.0, 30.0)).class(look.plate(if r.unread { look.accent } else { Color::TRANSPARENT }, 1.5));
        let all = row::with_capacity(3).push(unread).push(face).push(words).spacing(9).align_y(Vertical::Center).height(Length::Fill);
        let on = open || chosen;
        let class = if cursor && !on {
            look.colored(look.hover, look.hover, look.press, look.text, look.m)
        } else if on {
            let c = alpha(look.accent, if look.dark { 0.20 } else { 0.15 });
            look.colored(c, c, alpha(look.accent, 0.3), look.text, look.m)
        } else {
            look.flat(false, look.m)
        };
        let b = button::custom(all)
            .padding([6, 10, 6, 4])
            .width(Length::Fill)
            .height(row_height(self.config.dense))
            .class(class)
            .on_press(Message::Open(r.thread));
        let menu = Menu::Row(r.thread);
        let b = mouse_area(b)
            .on_enter(Message::Hover(r.thread, true))
            .on_exit(Message::Hover(r.thread, false))
            .on_right_press(Message::Menu(Some(menu.clone())));
        let many = if chosen { self.chosen.len() } else { 1 };
        let b = widget::dnd_source::<Message, Dragged>(b)
            .action(DndAction::Move)
            .drag_content(|| Dragged)
            .drag_icon(move |_| (dragged(many), cosmic::iced::core::widget::tree::State::None, Vector::new(-14.0, -10.0)))
            .on_start(Some(Message::Drag(r.thread)))
            .on_cancel(Some(Message::DragEnd))
            .on_finish(Some(Message::DragEnd));
        let mut p = widget::popover(b).on_close(Message::Menu(None)).position(widget::popover::Position::Bottom);
        if self.menu == Some(menu) {
            p = p.popup(self.row_menu(look, r));
        }
        p.into()
    }

    /// A place in the sidebar that conversations can be dropped on.
    fn droppable<'a>(&self, look: Look, p: Place, e: Element<'a, Message>) -> Element<'a, Message> {
        let Some(s) = spot(p) else { return e };
        let over = self.over == Some(s);
        let e = container(e).class(if over {
            look.framed(alpha(look.accent, 0.15), look.m, look.accent, 1.5)
        } else {
            look.plate(Color::TRANSPARENT, look.m)
        });
        // The same every time, as what is held over it was given the old one
        let id = match s {
            Spot::Do(c) => 0x6b75_0000 + c as u64,
            Spot::Folder(id) => 0x6b76_0000_0000 + id.unsigned_abs(),
        };
        widget::dnd_destination(e, vec![DRAGGED.into()])
            .drag_id(id)
            .action(DndAction::Move)
            .preferred_action(DndAction::Move)
            .on_enter(move |_, _, _| Message::DragOver(s, true))
            .on_leave(move || Message::DragOver(s, false))
            .on_finish(move |_, _, _, _, _| Message::DropOn(s))
            .into()
    }

    /// For all that are chosen, when it is one of them.
    fn row_menu(&self, look: Look, r: &Row) -> Element<'_, Message> {
        let many = self.chosen.len() > 1 && self.chosen.contains(&r.thread);
        let here = |role| self.place == Place::Mail(View::Role(role)) && self.find.is_none();
        let mut all = vec![];
        if !many {
            all.extend([Cmd::Reply, Cmd::Forward]);
        }
        all.push(if here(Role::Archive) || here(Role::Trash) || here(Role::Junk) { Cmd::ToInbox } else { Cmd::Archive });
        all.extend([Cmd::Delete, Cmd::Snooze, Cmd::MoveTo, if r.unread { Cmd::Read } else { Cmd::Unread }, Cmd::Star, Cmd::Mute]);
        if !here(Role::Junk) {
            all.push(Cmd::Spam);
        }
        if !many {
            all.push(Cmd::Block);
        }
        // As it is decided when it is done: for all of them
        let acted = self.rows.iter().filter(|o| if many { self.chosen.contains(&o.thread) } else { o.thread == r.thread });
        let (starred, muted) = (acted.clone().all(|o| o.starred), acted.clone().all(|o| o.muted));
        let words = |c| match c {
            Cmd::Star if starred => tr("Ta bort stjärnan", "Remove the star"),
            Cmd::Mute if muted => tr("Sluta tysta samtalet", "Unmute the conversation"),
            c => c.title(),
        };
        let mut items: Vec<_> = all.into_iter().map(|c| (c.icon(), words(c).to_string(), Message::DoTo(c, r.thread))).collect();
        let choose = if self.chosen.contains(&r.thread) { tr("Avmarkera", "Deselect") } else { Cmd::Choose.title() };
        items.push((Cmd::Choose.icon(), choose.into(), Message::Choose(r.thread)));
        crate::reader::menu(look, items)
    }

    fn saved_list(&self, look: Look) -> Element<'_, Message> {
        if self.saved.is_empty() {
            return self.empty(look);
        }
        let all = self.saved.iter().map(|s| saved_row(look, s, self.draft_at == Some(s.id)));
        self.rolling(column::with_children(all).padding([0, 8, 12, 8]).spacing(2).into())
    }

    fn outbox_list(&self, look: Look) -> Element<'_, Message> {
        if self.outbox.is_empty() {
            return self.empty(look);
        }
        let all = self.outbox.iter().map(|o| waiting_row(look, o));
        scroll(column::with_children(all).padding([0, 8, 12, 8]).spacing(8)).width(Length::Fill).height(Length::Fill).into()
    }
}

/// A search to go over to.
fn chip<'a>(look: Look, label: String, on: bool, text: String) -> Element<'a, Message> {
    let edge = if on { look.accent } else { look.line };
    let b =
        button::custom(small(label).width(Length::Shrink)).padding([4, 10]).class(look.flat(on, look.l)).on_press(Message::FindWith(text));
    container(b).class(look.framed(Color::TRANSPARENT, look.l, edge, 1.0)).into()
}

pub fn saved_height(s: &Saved) -> f32 {
    if s.elsewhere { 96.0 } else { 78.0 }
}

fn saved_row(look: Look, s: &Saved, at: bool) -> Element<'_, Message> {
    let to = if s.draft.to.trim().is_empty() { tr("(ingen mottagare)", "(no recipient)") } else { s.draft.to.as_str() };
    let subject = if s.draft.subject.trim().is_empty() { tr("(inget ämne)", "(no subject)") } else { s.draft.subject.as_str() };
    let mut body = s.draft.body.split_whitespace().take(24).collect::<Vec<_>>().join(" ");
    if body.is_empty() {
        let names = s.draft.files.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        body = names.collect::<Vec<_>>().join(", ");
    }
    let c = column::with_capacity(4)
        .push(
            row::with_capacity(2)
                .push(line(to).font(cosmic::font::semibold()).width(Length::Fill))
                .push(small(when::short(s.changed)).width(Length::Shrink).class(color(look.dim)))
                .spacing(8),
        )
        .push(line(subject).size(13.5))
        .push(small(body).class(color(look.dim)))
        .push_maybe(s.elsewhere.then(|| small(tr("Påbörjat på en annan enhet", "Begun on another device")).class(color(look.accent_text))))
        .spacing(2)
        .width(Length::Fill);
    let c = container(c).center_y(Length::Fill);
    let b = button::custom(c).padding([0, 12]).height(saved_height(s)).width(Length::Fill).class(look.row(at));
    let b = b.on_press(Message::OpenSaved(s.id));
    let drop =
        icon_button(look, "user-trash-symbolic", tr("Kasta utkastet", "Discard the draft").into(), false, Some(Message::DropSaved(s.id)));
    row::with_capacity(2).push(b).push(drop).align_y(Vertical::Center).into()
}

fn waiting_row(look: Look, o: &Outgoing) -> Element<'_, Message> {
    let words = match &o.error {
        Some(e) => small(e.as_str()).wrapping(cosmic::iced::advanced::text::Wrapping::WordOrGlyph).class(color(look.danger)),
        None => small(if sv() { format!("Skickas {}", when::long(o.send_at)) } else { format!("Will be sent {}", when::long(o.send_at)) })
            .class(color(look.dim)),
    };
    let buttons = row::with_capacity(2)
        .push(act(look, None, tr("Ändra", "Edit"), false, Some(Message::TakeBack(o.id))))
        .push(act(look, None, tr("Skicka nu", "Send now"), false, Some(Message::SendNow(o.id))))
        .spacing(8);
    let c = column::with_capacity(4)
        .push(line(o.draft.to.as_str()).font(cosmic::font::semibold()))
        .push(line(o.draft.subject.as_str()).size(13.5))
        .push(words)
        .push(buttons)
        .spacing(6);
    container(c).padding([10, 12]).width(Length::Fill).class(look.framed(look.raised()[0], look.m, look.line, 1.0)).into()
}

fn tab<'a>(look: Look, k: Category, n: usize, on: bool) -> Element<'a, Message> {
    let ink = if on { look.accent_text } else { look.dim };
    let mut r = row::with_capacity(3).spacing(6).align_y(Vertical::Center);
    r = r.push(small(k.words()).size(13.0).width(Length::Shrink).font(if on { cosmic::font::semibold() } else { cosmic::font::default() }));
    if n > 0 {
        r = r.push(small(n.to_string()).size(11.5).width(Length::Shrink).class(color(ink)));
    }
    button::custom(r).padding([6, 10]).class(look.flat(on, look.m)).on_press(Message::Tab(k)).into()
}

/// What is dragged from the list. Other programs are told nothing of it, and
/// what they drag here themselves moves nothing.
struct Dragged;

const DRAGGED: &str = "application/x-kuvert-conversations";

impl cosmic::iced::clipboard::mime::AsMimeTypes for Dragged {
    fn available(&self) -> std::borrow::Cow<'static, [String]> {
        vec![DRAGGED.to_string()].into()
    }

    fn as_bytes(&self, mime: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
        (mime == DRAGGED).then(|| b"1".as_slice().into())
    }
}

fn dragged(n: usize) -> Element<'static, ()> {
    let look = Look::now();
    let words = if sv() { format!("{n} samtal") } else { format!("{n} {}", if n == 1 { "conversation" } else { "conversations" }) };
    let r = row::with_capacity(2)
        .push(art::icon("kuvert:mail", 16))
        .push(text::body(words).font(cosmic::font::semibold()))
        .spacing(9)
        .align_y(Vertical::Center);
    container(r).padding([8, 14]).class(look.framed(look.raised()[1], look.m, look.accent, 1.0)).into()
}

/// Where in the sidebar conversations can be dropped, and what comes of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Do(Cmd),
    Folder(i64),
}

fn spot(p: Place) -> Option<Spot> {
    Some(match p {
        Place::Mail(View::Role(Role::Inbox)) => Spot::Do(Cmd::ToInbox),
        Place::Mail(View::Role(Role::Archive)) => Spot::Do(Cmd::Archive),
        Place::Mail(View::Role(Role::Junk)) => Spot::Do(Cmd::Spam),
        Place::Mail(View::Role(Role::Trash)) => Spot::Do(Cmd::Delete),
        Place::Mail(View::Starred) => Spot::Do(Cmd::Star),
        Place::Mail(View::Snoozed) => Spot::Do(Cmd::Snooze),
        Place::Mail(View::Folder(id)) => Spot::Folder(id),
        _ => return None,
    })
}

fn side_row<'a>(
    look: Look,
    icon: Element<'a, Message>,
    label: &'a str,
    count: usize,
    strong: bool,
    on: bool,
    m: Message,
) -> Element<'a, Message> {
    let mut words = line(label).width(Length::Fill);
    if strong && count > 0 {
        words = words.font(cosmic::font::semibold());
    }
    let mut r = row::with_capacity(3).push(icon).push(words).spacing(11).align_y(Vertical::Center);
    if count > 0 {
        r = r.push(small(count.to_string()).width(Length::Shrink).class(color(if on { look.accent_text } else { look.dim })));
    }
    button::custom(r).padding([8, 12]).width(Length::Fill).class(look.flat(on, look.m)).on_press(m).into()
}

/// Only what the user has to know.
fn trouble(s: &State) -> Option<String> {
    match s {
        State::Online | State::Connecting | State::Busy => None,
        State::Offline(e) if e.is_empty() => Some(tr("Ingen kontakt", "Offline").into()),
        State::Offline(e) => Some(e.clone()),
        State::Login(_) => Some(tr("Logga in igen", "Log in again").into()),
    }
}

fn toast_view(look: Look, left: f32, t: &crate::app::Toast) -> Element<'_, Message> {
    let words = text::body(t.text.as_str()).wrapping(cosmic::iced::advanced::text::Wrapping::WordOrGlyph);
    let mut r = row::with_capacity(3).push(container(words).max_width(560.0).padding([4, 8, 4, 0])).spacing(6).align_y(Vertical::Center);
    if t.undo.is_some() {
        let undo = text::body(tr("Ångra", "Undo")).font(cosmic::font::semibold()).class(color(look.accent_text));
        r = r.push(button::custom(undo).padding([6, 12]).class(look.flat(false, look.m)).on_press(Message::UndoToast));
    }
    r = r.push(icon_button(look, "window-close-symbolic", tr("Stäng", "Close").into(), false, Some(Message::HideToast(t.id))));
    container(opaque(container(r).padding([6, 8, 6, 18]).class(look.floating(look.l))))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Left)
        .align_y(Vertical::Bottom)
        // Over the list, where it is not in the way of what is written
        .padding(cosmic::iced::Padding { top: 0.0, right: 12.0, bottom: 18.0, left })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_line_is() {
        let row = |thread, date| Row {
            thread,
            account: 1,
            messages: vec![],
            hit: None,
            date,
            from: kuvert_core::address::Address::default(),
            people: String::new(),
            subject: String::new(),
            preview: String::new(),
            count: 1,
            unread: false,
            starred: false,
            files: false,
            answered: false,
            category: Category::Main,
            snoozed: None,
            unanswered: false,
            muted: false,
        };
        let now = when::now();
        let row_h = row_height(true);
        let rows = [row(1, now), row(2, now), row(3, now - 400 * 86400)];
        assert_eq!(place_of(&rows, 1, row_h), Some(HEAD));
        assert_eq!(place_of(&rows, 2, row_h), Some(HEAD + row_h));
        assert_eq!(place_of(&rows, 3, row_h), Some(2.0 * HEAD + 2.0 * row_h));
        assert_eq!(place_of(&rows, 4, row_h), None);
    }
}
