//! Questions in the middle of the window, and the settings.

use cosmic::Element;
use cosmic::iced::Length;
use cosmic::iced::advanced::text::Wrapping;
use cosmic::iced::alignment::Vertical;
use cosmic::iced::{Color, clipboard};
use cosmic::widget::{Id, button, checkbox, column, container, row, text, text_input, toggler};
use kuvert_core::address::{Address, parse_list};
use kuvert_core::agent::Setup;
use kuvert_core::compose::Draft;
use kuvert_core::engine::Command;
use kuvert_core::links::Doubt;
use kuvert_core::message::Auth;
use kuvert_core::provider::Provider;
use kuvert_core::store::{self, Account, Role, Subscription, View};
use kuvert_core::{files, fuzzy, remote, sv, tr, when};

use crate::app::{App, Message, Overlay, Place, Task, blocking, future, launch};
use crate::art;
use crate::cmd::Cmd;
use crate::login::LoginMessage;
use crate::post::Job;
use crate::reader::{ReaderMessage, plate};
use crate::style::{Look, act, choice, color, dot, fill, gap, icon_button, line, mix, quiet, scroll, small, tinted};
use crate::write::WriteMessage;

pub enum Dialog {
    Login,
    Settings(Option<Edited>),
    Keys,
    Snooze,
    Folders(String, Option<Always>),
    /// Where a link leads, what is odd about it, and whether the message is.
    Link(String, Vec<Doubt>, bool),
    RiskyFile(i64, usize, String),
    /// Conversations and messages, and whether there are more on the server.
    DeleteForever(Vec<i64>, Vec<i64>, bool),
    Unsubscribe(Box<store::Message>),
    SendAnyway(Vec<String>, Option<i64>),
    LogOut(Account),
    /// The newsletters, when they have been counted.
    Lists(Option<Vec<List>>),
    /// What a template is to be called.
    Template(String),
    /// The name to give it, and who they are.
    Group(String, Vec<Address>),
    /// What the search that is written in the field is to be called.
    Search(String),
    /// Somebody that there is mail from.
    Person(Box<store::Person>),
    /// The message that is a file.
    Loose,
    /// A file that is a picture: of which message, and in which place.
    Picture(i64, usize, String, crate::reader::Picture),
    /// The words in one, in the same way.
    Words(i64, usize, String, String),
}

/// Whether all that comes from the sender is to go to the same folder.
pub struct Always {
    pub account: i64,
    pub email: String,
    pub on: bool,
    /// The folder it goes to already.
    pub was: Option<i64>,
}

/// One of them, and what the user has done about it just now. It stays where
/// it is: the next one is not to come under the pointer.
pub struct List {
    of: Subscription,
    asked: bool,
    left: bool,
    /// What was done to throw them away, to know it by if it is undone.
    thrown: Option<Vec<i64>>,
}

/// An account whose name and signature are being changed.
pub struct Edited {
    account: Account,
    signature: cosmic::widget::text_editor::Content<cosmic::Renderer>,
}

#[derive(Debug, Clone)]
pub enum DialogMessage {
    Close,
    Submit,
    Input(String),
    Open(String),
    Copy(String),
    Set(Setting),
    Edit(i64),
    EditDone,
    Name(String),
    Aliases(String),
    Colour(usize),
    Signature(cosmic::widget::text_editor::Action),
    LogOut(i64),
    ForgetPictures(String),
    ForgetWord(String),
    Unblock(String),
    Always(bool),
    /// A folder that is not there yet: it shows when the server has made it.
    NewFolder(i64, String),
    DropRule(i64, String),
    DropTemplate(i64),
    DropGroup(i64),
    Lists(Result<Vec<Subscription>, String>),
    /// By the number of its newest message.
    Leave(i64),
    HasLeft(i64, Result<(), String>),
    ThrowAll(i64),
    /// Only the last one is kept from now on, or no more.
    OnlyLast(i64),
    /// Whose, whether so, how it is told of, and what was thrown away.
    OnlyLasts(String, bool, String, Result<Vec<(i64, store::Op)>, String>),
    Thrown(i64, String, Result<Vec<(i64, store::Op)>, String>),
    /// The one that is shown is a favourite from now on, or no more.
    Dear(bool),
    /// All the mail, or all the files, from an address.
    AllFrom(String),
    FilesFrom(String),
    WriteTo(String),
}

#[derive(Debug, Clone)]
pub enum Setting {
    Undo(u32),
    Split(bool),
    Dense(bool),
    Letters(bool),
    OpenNext(bool),
    Spelling(bool),
    /// Of any mail, and only of that from the favourites.
    Notify(bool, bool),
    Background(bool),
    Autostart(bool),
    Standard(bool),
    OnlyHere(bool),
    AskAgain,
}

fn say(m: DialogMessage) -> Message {
    Message::Dialog(m)
}

fn field() -> Id {
    Id::new("dialog")
}

impl Dialog {
    pub fn settings() -> Self {
        Self::Settings(None)
    }

    pub fn start(&self) -> Task {
        match self {
            Self::Folders(..) | Self::Template(_) | Self::Search(_) | Self::Group(..) => text_input::focus(field()),
            _ => crate::app::unfocus(),
        }
    }
}

impl App {
    pub fn dialog(&mut self) -> Option<&mut Dialog> {
        match &mut self.overlay {
            Some(Overlay::Dialog(d)) => Some(d),
            _ => None,
        }
    }

    /// The folders of the accounts that the chosen conversations are in.
    /// The one that all that is to be moved is in.
    fn one_account(&self) -> Option<i64> {
        let target = self.target();
        let mut all: Vec<i64> = self.rows.iter().filter(|r| target.contains(&r.thread)).map(|r| r.account).collect();
        if all.is_empty() {
            all = self.open.iter().flat_map(|c| c.letters.iter().map(|l| l.m.account)).collect();
        }
        all.dedup();
        if let [a] = all[..] { Some(a) } else { None }
    }

    /// What has been written, when there is no such folder.
    fn unmade(&self, query: &str) -> Option<DialogMessage> {
        let (name, account) = (query.trim(), self.one_account()?);
        let known =
            |f: &store::Folder| f.account == account && [f.words(), &f.title].iter().any(|t| t.to_lowercase() == name.to_lowercase());
        let good = !name.is_empty() && name.chars().count() <= 100 && !name.chars().any(char::is_control);
        (good && !self.folders.iter().any(known)).then(|| DialogMessage::NewFolder(account, name.into()))
    }

    fn suited(&self, query: &str) -> Vec<&store::Folder> {
        // One folder cannot take what is in several accounts
        let Some(account) = self.one_account() else { return vec![] };
        // Where it is already
        let here = self.find.is_none().then_some(self.place);
        let mut v: Vec<(i32, &store::Folder)> = self
            .folders
            .iter()
            .filter(|f| {
                f.account == account
                    && !matches!(f.role, Role::Sent | Role::Drafts)
                    && here != Some(Place::Mail(View::Role(f.role)))
                    && here != Some(Place::Mail(View::Folder(f.id)))
            })
            .filter_map(|f| Some((fuzzy::score(query, f.words())?, f)))
            .collect();
        v.sort_by_key(|(p, f)| (std::cmp::Reverse(*p), f.role as i64 == Role::Other as i64, f.words().to_string()));
        v.into_iter().map(|(_, f)| f).collect()
    }

    #[allow(clippy::too_many_lines)]
    pub fn dialog_update(&mut self, m: DialogMessage) -> Task {
        match m {
            DialogMessage::Dear(on) => {
                let post = self.post.clone();
                let (Some(Dialog::Person(p)), Some(post)) = (self.dialog(), post) else { return Task::none() };
                p.dear = on;
                let a = p.address.clone();
                self.write_down(move || post.store.hold_dear(&a, on))
            }
            DialogMessage::AllFrom(email) => {
                self.overlay = None;
                self.handle(Message::Find(format!("{}:{email}", tr("med", "with"))))
            }
            DialogMessage::FilesFrom(email) => {
                self.overlay = None;
                let t = self.go(crate::app::Place::Files);
                let there = self.files_update(crate::filed::FilesMessage::Words(email));
                Task::batch([t, there])
            }
            DialogMessage::WriteTo(who) => {
                self.overlay = None;
                self.reader_update(ReaderMessage::WriteTo(who))
            }
            DialogMessage::Close => {
                if matches!(self.dialog(), Some(Dialog::Login)) && !self.accounts.is_empty() {
                    self.login = None;
                }
                self.overlay = None;
                Task::none()
            }
            DialogMessage::Submit => self.submit(),
            DialogMessage::Input(s) => {
                if let Some(Dialog::Folders(q, _) | Dialog::Template(q) | Dialog::Search(q) | Dialog::Group(q, _)) = self.dialog() {
                    *q = s;
                }
                Task::none()
            }
            DialogMessage::Open(u) => {
                self.overlay = None;
                match launch(&u) {
                    Ok(()) => Task::none(),
                    Err(e) => self.say(e),
                }
            }
            DialogMessage::Copy(s) => {
                self.overlay = None;
                let t = self.say(tr("Kopierat", "Copied"));
                Task::batch([clipboard::write(s), t])
            }
            DialogMessage::Set(s) => {
                let c = &mut self.config;
                match s {
                    Setting::Undo(n) => c.undo_seconds = n,
                    Setting::Split(on) => c.split = on,
                    Setting::Dense(on) => c.dense = on,
                    Setting::Spelling(on) => c.spelling = on,
                    Setting::Letters(on) => c.letter_keys = on,
                    Setting::OpenNext(on) => c.open_next = on,
                    Setting::Notify(on, dear) => (c.notify, c.notify_dear) = (on, dear),
                    Setting::Background(on) => {
                        (c.background, c.background_told) = (on, true);
                        if !on && self.autostart {
                            self.autostart = kuvert_core::config::set_autostart(false).is_err();
                        }
                    }
                    Setting::Autostart(on) => match kuvert_core::config::set_autostart(on) {
                        Ok(()) => self.autostart = on,
                        Err(e) => return self.say(e),
                    },
                    Setting::Standard(on) => match kuvert_core::standard::set(on) {
                        Ok(()) => self.standard = kuvert_core::standard::is_ours(),
                        Err(e) => return self.say(e),
                    },
                    Setting::OnlyHere(on) => c.agent_only_here = on,
                    Setting::AskAgain => c.agent_reader = None,
                }
                Task::batch([self.save_config(), self.refresh(), self.load_speller()])
            }
            DialogMessage::Edit(id) => {
                let Some(a) = self.account_of(id).cloned() else { return Task::none() };
                let signature = cosmic::widget::text_editor::Content::with_text(&a.signature);
                self.overlay = Some(Overlay::Dialog(Box::new(Dialog::Settings(Some(Edited { account: a, signature })))));
                Task::none()
            }
            DialogMessage::EditDone => {
                let Some(Dialog::Settings(e)) = self.dialog() else { return Task::none() };
                let aliases = e.as_ref().map(|e| e.account.aliases.clone()).unwrap_or_default();
                let all = kuvert_core::address::parse_list(&aliases);
                if let Some(bad) = all.iter().find(|a| !kuvert_core::address::valid(&a.email)) {
                    let words =
                        tr("Det här är ingen adress. Skriv komma mellan adresserna:", "This is no address. Write a comma between them:");
                    let words = format!("{words} {}", if bad.email.is_empty() { &bad.name } else { &bad.email });
                    return self.say(words);
                }
                let (Some(e), Some(post)) = (e.take(), self.post.clone()) else { return Task::none() };
                let mut a = e.account;
                a.signature = e.signature.text().trim_end().to_string();
                self.write_down(move || post.store.change_account(&a))
            }
            DialogMessage::Name(s) => {
                if let Some(Dialog::Settings(Some(e))) = self.dialog() {
                    e.account.name = s;
                }
                Task::none()
            }
            DialogMessage::Aliases(s) => {
                if let Some(Dialog::Settings(Some(e))) = self.dialog() {
                    e.account.aliases = s;
                }
                Task::none()
            }
            DialogMessage::Colour(n) => {
                if let Some(Dialog::Settings(Some(e))) = self.dialog() {
                    e.account.color = n;
                }
                Task::none()
            }
            DialogMessage::Signature(a) => {
                if let Some(Dialog::Settings(Some(e))) = self.dialog() {
                    e.signature.perform(a);
                }
                Task::none()
            }
            DialogMessage::LogOut(id) => {
                let Some(a) = self.account_of(id).cloned() else { return Task::none() };
                self.ask(Dialog::LogOut(a))
            }
            DialogMessage::ForgetPictures(s) => {
                self.config.pictures_from.retain(|p| *p != s);
                self.save_config()
            }
            DialogMessage::ForgetWord(w) => self.unlearn(&w),
            DialogMessage::Always(on) => {
                if let Some(Dialog::Folders(_, Some(a))) = self.dialog() {
                    a.on = on;
                }
                Task::none()
            }
            DialogMessage::NewFolder(account, name) => {
                if let Some(post) = &self.post {
                    post.job(Job::Tell(account, Command::NewFolder(name.clone())));
                }
                let words = if sv() { format!("Skapar mappen {name} …") } else { format!("Making the folder {name} …") };
                self.toast(words, None, 3)
            }
            DialogMessage::DropRule(account, email) => {
                let r = self.post.as_ref().map_or(Ok(()), |p| p.store.set_rule(account, &email, None));
                self.look_up();
                r.map_or_else(|e| self.say(e), |()| Task::none())
            }
            DialogMessage::Thrown(id, words, result) => {
                if let (Some(Dialog::Lists(Some(all))), Ok(v)) = (self.dialog(), &result)
                    && let Some(l) = all.iter_mut().find(|l| l.of.newest.id == id && !v.is_empty())
                {
                    l.thrown = Some(v.iter().map(|(n, _)| *n).collect());
                }
                self.handle(Message::Moved { words, result })
            }
            DialogMessage::OnlyLasts(email, on, words, r) => {
                let t = self.refresh();
                let said = match r {
                    Ok(v) if v.is_empty() => self.say(words),
                    Ok(v) => self.toast(words, Some(crate::app::Undo::OnlyLast(email, v)), crate::app::PATIENCE as u64),
                    Err(e) => {
                        self.only_last_shown(&email, !on);
                        self.say(e)
                    }
                };
                Task::batch([t, said])
            }
            DialogMessage::Unblock(s) => {
                let r = self.post.as_ref().map_or(Ok(()), |p| p.store.block(&s, false));
                self.look_up();
                r.map_or_else(|e| self.say(e), |()| Task::none())
            }
            m @ (DialogMessage::Lists(_)
            | DialogMessage::Leave(_)
            | DialogMessage::HasLeft(..)
            | DialogMessage::ThrowAll(_)
            | DialogMessage::OnlyLast(_)) => self.lists_update(m),
            DialogMessage::DropGroup(id) => {
                let r = self.post.as_ref().map_or(Ok(()), |p| p.store.drop_group(id));
                self.look_up();
                r.map_or_else(|e| self.say(e), |()| Task::none())
            }
            DialogMessage::DropTemplate(id) => {
                let r = self.post.as_ref().map_or(Ok(()), |p| p.store.drop_template(id));
                self.look_up();
                r.map_or_else(|e| self.say(e), |()| Task::none())
            }
        }
    }

    pub fn only_last_shown(&mut self, email: &str, on: bool) {
        if let Some(Dialog::Lists(Some(all))) = self.dialog() {
            all.iter_mut().filter(|l| l.of.newest.head.from.is(email)).for_each(|l| l.of.only_last = on);
        }
    }

    pub fn show_lists(&mut self) -> Task {
        let Some(post) = self.post.clone() else { return Task::none() };
        let shown = self.ask(Dialog::Lists(None));
        Task::batch([shown, blocking(move || post.store.subscriptions(), |r| say(DialogMessage::Lists(r)))])
    }

    fn lists_update(&mut self, m: DialogMessage) -> Task {
        let Some(Dialog::Lists(all)) = self.dialog() else {
            // It has been closed in the meantime
            return match m {
                DialogMessage::HasLeft(_, r) => crate::app::message(Message::Reader(ReaderMessage::Unsubscribed(r))),
                _ => Task::none(),
            };
        };
        let id = match m {
            DialogMessage::Lists(Ok(v)) => {
                *all = Some(v.into_iter().map(|of| List { of, asked: false, left: false, thrown: None }).collect());
                return Task::none();
            }
            DialogMessage::Lists(Err(e)) => return self.say(e),
            DialogMessage::Leave(id) | DialogMessage::HasLeft(id, _) | DialogMessage::ThrowAll(id) | DialogMessage::OnlyLast(id) => id,
            _ => return Task::none(),
        };
        let Some(l) = all.iter_mut().flatten().find(|l| l.of.newest.id == id) else { return Task::none() };
        match m {
            DialogMessage::Leave(_) => {
                let m = &l.of.newest;
                match m.head.unsubscribe.one_click.clone().filter(|_| m.head.auth == Auth::Pass) {
                    Some(url) => {
                        l.asked = true;
                        future(async move { say(DialogMessage::HasLeft(id, remote::unsubscribe(&url).await)) })
                    }
                    // The user is told how first, as it takes more
                    None => {
                        let m = m.clone();
                        self.ask(Dialog::Unsubscribe(Box::new(m)))
                    }
                }
            }
            DialogMessage::HasLeft(_, r) => {
                (l.asked, l.left) = (false, r.is_ok());
                r.map_or_else(|e| self.say(e), |()| Task::none())
            }
            DialogMessage::OnlyLast(_) => {
                l.of.only_last = !l.of.only_last;
                let (m, on) = (l.of.newest.clone(), l.of.only_last);
                let email = m.head.from.email.clone();
                let Some(post) = self.post.clone() else { return Task::none() };
                let from = m.head.from.short();
                let words = match (on, sv()) {
                    (true, true) => format!("Bara det senaste från {from} behålls"),
                    (true, false) => format!("Only the last from {from} is kept"),
                    (false, true) => format!("Alla mejl från {from} behålls"),
                    (false, false) => format!("All mail from {from} is kept"),
                };
                blocking(
                    move || {
                        post.store.keep_only_last(&m.head.from.email, on)?;
                        let r = if on { post.store.throw_older(m.account, &m.head.from.email, crate::app::PATIENCE) } else { Ok(vec![]) };
                        post.work([m.account]);
                        r
                    },
                    move |r| say(DialogMessage::OnlyLasts(email, on, words, r)),
                )
            }
            _ => {
                let m = l.of.newest.clone();
                let Some(post) = self.post.clone() else { return Task::none() };
                let words = format!("{}: {}", tr("Till papperskorgen", "To the trash"), m.head.from.short());
                blocking(
                    move || {
                        let ids = post.store.letters_from(m.account, &m.head.from.email)?;
                        let r = post.store.move_to(&ids, Role::Trash, crate::app::PATIENCE);
                        post.work([m.account]);
                        r
                    },
                    move |r| say(DialogMessage::Thrown(id, words, r)),
                )
            }
        }
    }

    /// What was thrown away from the list has come back.
    pub fn thrown_back(&mut self, undone: &[(i64, store::Op)]) {
        if let Some(Dialog::Lists(Some(all))) = self.dialog() {
            for l in all {
                l.thrown.take_if(|t| t.iter().any(|n| undone.iter().any(|(u, _)| u == n)));
            }
        }
    }

    fn person_view<'a>(&'a self, look: Look, p: &'a store::Person) -> Element<'a, Message> {
        let a = &p.address;
        let own = self.own().iter().any(|o| a.is(o));
        let mut names = column::with_capacity(3).spacing(2).width(Length::Fill).push(title(a.short()));
        if !a.name.is_empty() {
            names = names.push(small(a.email.as_str()).class(color(look.dim)));
        }
        let known = match (p.got, own) {
            (1, false) if sv() => format!("Ett mejl, {}.", when::iso_day(p.first)),
            (1, false) => format!("One message, {}.", when::iso_day(p.first)),
            (_, true) => tr("Det är du.", "This is you.").into(),
            (0, _) if p.written => tr("Du har skrivit hit, men inte fått något.", "You have written here, but got nothing.").into(),
            (0, _) => tr("Ni har inte skrivit till varandra.", "You have not written to each other.").into(),
            (n, _) => {
                let since = when::iso_day(p.first);
                let answer = if p.written { "" } else { tr(" Du har aldrig svarat.", " You have never answered.") };
                if sv() { format!("{n} mejl sedan {since}.{answer}") } else { format!("{n} messages since {since}.{answer}") }
            }
        };
        names = names.push(quiet(look, known));
        let dear = icon_button(
            look,
            if p.dear { "kuvert:starred" } else { "kuvert:star" },
            if p.dear { tr("Inte favorit längre", "No longer a favourite") } else { tr("Gör till favorit", "Make a favourite") }.into(),
            p.dear,
            Some(say(DialogMessage::Dear(!p.dear))),
        );
        let top = row::with_capacity(3)
            .push(art::face(look, &a.name, &a.email, 56.0))
            .push(names)
            .push_maybe((!own).then_some(dear))
            .spacing(16)
            .align_y(Vertical::Center);
        let mut c = column::with_capacity(14).push(top).push(gap(1.0, 4.0)).spacing(2).width(Length::Fill);
        if p.blocked {
            let words = tr("Blockerad: mejl härifrån går till skräpposten.", "Blocked: mail from here goes to the spam.").to_string();
            c = c.push(crate::reader::plate(look, look.warn, "dialog-warning-symbolic", words, None));
        }
        if !p.recent.is_empty() {
            c = c.push(part(look, tr("Senaste samtalen", "The latest conversations")));
        }
        for r in &p.recent {
            c = c.push(pressed(look, "kuvert:mail", &r.subject, when::short(r.date), Message::GoTo(r.thread)));
        }
        if !p.files.is_empty() {
            c = c.push(part(look, tr("Senaste filerna", "The latest files")));
        }
        for f in &p.files {
            let Some(file) = &f.file else { continue };
            let show = Message::Files(crate::filed::FilesMessage::Show(f.thread, f.message));
            c = c.push(pressed(look, crate::reader::file_icon(file), &file.name, when::short(f.date), show));
        }
        let mut r = row::with_capacity(4).push(act(
            look,
            Some("kuvert:write"),
            tr("Skriv", "Write"),
            true,
            Some(say(DialogMessage::WriteTo(a.full()))),
        ));
        if !p.recent.is_empty() {
            r = r.push(act(look, None, tr("Alla mejl", "All mail"), false, Some(say(DialogMessage::AllFrom(a.email.clone())))));
        }
        if !p.files.is_empty() {
            r = r.push(act(look, None, tr("Alla filer", "All files"), false, Some(say(DialogMessage::FilesFrom(a.email.clone())))));
        }
        r = r.push(act(look, None, tr("Kopiera adressen", "Copy the address"), false, Some(say(DialogMessage::Copy(a.email.clone())))));
        c.push(gap(1.0, 12.0)).push(r.spacing(8).wrap()).into()
    }

    fn lists_view<'a>(&self, look: Look, all: Option<&'a [List]>) -> Element<'a, Message> {
        let head = row::with_capacity(2)
            .push(title(Cmd::Lists.title()))
            .push(icon_button(look, "window-close-symbolic", tr("Stäng", "Close").into(), false, Some(say(DialogMessage::Close))))
            .align_y(Vertical::Center);
        let words = match all {
            None => tr("Räknar …", "Counting …"),
            Some([]) => tr("Inga nyhetsbrev det senaste halvåret.", "No newsletters in the last half year."),
            Some(_) => tr(
                "Det som har kommit det senaste halvåret, med det du läser minst först. Stjärnmärkta mejl kastas aldrig härifrån.",
                "What has come in the last half year, with what you read the least first. Starred messages are never thrown away from here.",
            ),
        };
        let mut c = column::with_capacity(all.map_or(0, <[_]>::len)).spacing(2);
        for l in all.into_iter().flatten() {
            let s = &l.of;
            let (m, from) = (&s.newest, &s.newest.head.from);
            let all = kuvert_core::mails(usize::try_from(s.count).unwrap_or(0));
            let counted = match (s.unread, sv()) {
                _ if l.thrown.is_some() => tr("I papperskorgen", "In the trash").into(),
                (0, true) => format!("{all}, {}", if s.count == 1 { "läst" } else { "alla lästa" }),
                (0, false) => format!("{all}, {}", if s.count == 1 { "read" } else { "all read" }),
                (n, true) => format!("{all}, {n} {}", if n == 1 { "oläst" } else { "olästa" }),
                (n, false) => format!("{all}, {n} unread"),
            };
            let names = column::with_capacity(2)
                .push(line(from.short()).font(cosmic::font::semibold()))
                .push(small(format!("{counted} · {}", from.email)).wrapping(Wrapping::None).class(color(look.dim)))
                .width(Length::Fill);
            let leave: Element<'_, Message> = if l.asked || l.left {
                let words = if l.left { tr("Avanmäld", "Unsubscribed") } else { "…" };
                container(small(words).width(Length::Shrink).class(color(look.good))).padding([8, 12]).into()
            } else {
                act(look, None, tr("Avanmäl", "Unsubscribe"), false, Some(say(DialogMessage::Leave(m.id))))
            };
            let bin = l.thrown.is_none().then(|| say(DialogMessage::ThrowAll(m.id)));
            let last = icon_button(
                look,
                "kuvert:last",
                if s.only_last {
                    tr(
                        "Bara det senaste behålls i inkorgen. Tryck för att behålla alla.",
                        "Only the last is kept in the inbox. Press to keep all.",
                    )
                } else {
                    tr("Behåll bara det senaste i inkorgen, nu och framöver", "Keep only the last in the inbox, now and from now on")
                }
                .into(),
                s.only_last,
                Some(say(DialogMessage::OnlyLast(m.id))),
            );
            let throw = tr("Kasta alla från avsändaren", "Throw away all from the sender");
            let r = row::with_capacity(5)
                .push(art::face(look, &from.name, &from.email, 34.0))
                .push(names)
                .push(leave)
                .push(last)
                .push(icon_button(look, Cmd::Delete.icon(), throw.into(), false, bin))
                .spacing(12)
                .align_y(Vertical::Center);
            c = c.push(container(r).padding([7, 0]));
        }
        column::with_capacity(3)
            .push(head)
            .push(quiet(look, words))
            .push(container(scroll(container(c).padding([0, 14, 0, 0]))).max_height(520.0))
            .spacing(10)
            .into()
    }

    /// The button that Enter stands for. Dangerous things have none.
    fn submit(&mut self) -> Task {
        let pick = match self.dialog() {
            Some(Dialog::Folders(q, _)) => Some(q.clone()),
            _ => None,
        };
        if let Some(q) = pick {
            let first = self.suited(&q).first().map(|f| f.id);
            if let (None, Some(m)) = (first, self.unmade(&q)) {
                return self.dialog_update(m);
            }
            return first.map_or_else(Task::none, |id| crate::app::message(Message::MoveInto(id)));
        }
        if let Some(Dialog::Search(name)) = self.dialog() {
            let name = name.trim().to_string();
            let Some(text) = self.find.as_ref().map(|f| f.text.clone()).filter(|_| !name.is_empty()) else { return Task::none() };
            self.overlay = None;
            return self.keep_search(&name, &text);
        }
        if let Some(Dialog::Group(name, all)) = self.dialog() {
            let (name, all) = (name.trim().to_string(), all.clone());
            let Some(post) = self.post.as_ref().filter(|_| !name.is_empty()) else { return Task::none() };
            let r = post.store.save_group(&name, &all);
            self.overlay = None;
            return self.say(match r {
                Ok(()) if sv() => format!("Gruppen är sparad. Skriv ”{name}” som mottagare nästa gång."),
                Ok(()) => format!("The group is saved. Write “{name}” as the recipient next time."),
                Err(e) => e,
            });
        }
        if let Some(Dialog::Template(name)) = self.dialog() {
            let name = name.trim().to_string();
            if name.is_empty() {
                return Task::none();
            }
            self.overlay = None;
            return self.save_template(&name);
        }
        let Some(Overlay::Dialog(d)) = self.overlay.take_if(|o| {
            matches!(o, Overlay::Dialog(d) if matches!(**d, Dialog::DeleteForever(..) | Dialog::Unsubscribe(_) | Dialog::LogOut(_) | Dialog::RiskyFile(..)))
        }) else {
            return Task::none();
        };
        match *d {
            Dialog::DeleteForever(threads, ids, _) => self.delete_forever(&threads, ids),
            Dialog::Unsubscribe(m) => self.unsubscribe(&m),
            Dialog::RiskyFile(id, i, _) => self.reader_update(ReaderMessage::SaveFile(id, i)),
            Dialog::LogOut(a) => {
                if let Some(p) = &self.post {
                    p.job(Job::Remove(a.clone()));
                }
                if self.writing.as_ref().is_some_and(|w| w.account == a.id) {
                    self.writing = None;
                }
                self.say(if sv() { format!("Loggar ut {} …", a.email) } else { format!("Logging out {} …", a.email) })
            }
            _ => Task::none(),
        }
    }

    /// By asking the sender's server, by a message, or on a page: the first
    /// that there is. The first two only when it is certain who sent it.
    fn unsubscribe(&mut self, m: &store::Message) -> Task {
        let u = &m.head.unsubscribe;
        let sure = m.head.auth == Auth::Pass;
        if let Some(url) = u.one_click.clone().filter(|_| sure) {
            return future(async move { Message::Reader(ReaderMessage::Unsubscribed(remote::unsubscribe(&url).await)) });
        }
        if let (Some(mut d), Some(a), Some(post)) =
            (u.mail.as_deref().and_then(Draft::leave), self.account_of(m.account).cloned(), self.post.clone())
        {
            // The list only knows the address that it writes to
            d.from = a.reached(&m.head);
            if !sure {
                // The user sees it first, and sends it or not
                return self.edit(a.id, d, None);
            }
            return blocking(
                move || {
                    let built = d.build(&a.address_of(&d.from))?;
                    post.store.send(a.id, &d, &built, when::now())?;
                    post.work([a.id]);
                    Ok(())
                },
                |r| Message::Reader(ReaderMessage::Unsubscribed(r)),
            );
        }
        match u.web.as_ref().or(u.one_click.as_ref()) {
            Some(w) => crate::app::message(Message::Reader(ReaderMessage::Link(w.clone(), String::new()))),
            None => Task::none(),
        }
    }

    // ── What they look like ─────────────────────────────────────────────

    #[allow(clippy::too_many_lines)]
    pub fn dialog_view<'a>(&'a self, d: &'a Dialog) -> (Element<'a, Message>, f32) {
        let look = Look::now();
        let (e, width): (Element<'a, Message>, f32) = match d {
            Dialog::Login => (container(self.login_view(look)).padding(8).into(), 580.0),
            Dialog::Settings(None) => (self.settings_view(look), 640.0),
            Dialog::Settings(Some(e)) => (account_view(look, e), 560.0),
            Dialog::Loose => (self.loose_view(look), 720.0),
            Dialog::Person(p) => (self.person_view(look, p), 480.0),
            Dialog::Lists(all) => (self.lists_view(look, all.as_deref()), 640.0),
            Dialog::Keys => (keys_view(look), 720.0),
            Dialog::Snooze => {
                let mut c = column::with_capacity(8).push(title(tr("Kommer tillbaka …", "Comes back …"))).spacing(4);
                for (s, t) in when::later() {
                    let r = row::with_capacity(3)
                        .push(art::icon("kuvert:snooze", 18))
                        .push(line(s))
                        .push(small(when::long(t)).width(Length::Shrink).class(color(look.dim)))
                        .spacing(12)
                        .align_y(Vertical::Center);
                    c = c.push(
                        button::custom(r)
                            .padding([11, 12])
                            .width(Length::Fill)
                            .class(look.flat(false, look.m))
                            .on_press(Message::SnoozeUntil(t)),
                    );
                }
                (
                    c.push(gap(1.0, 4.0))
                        .push(quiet(
                            look,
                            tr(
                                "Bara i Kuvert: på servern ligger mejlet kvar i inkorgen.",
                                "Only in Kuvert: on the server the message stays in the inbox.",
                            ),
                        ))
                        .into(),
                    420.0,
                )
            }
            Dialog::Folders(q, always) => {
                let f = text_input::text_input(tr("Mapp", "Folder"), q.as_str())
                    .id(field())
                    .on_input(|s| say(DialogMessage::Input(s)))
                    .on_submit(|_| say(DialogMessage::Submit))
                    .width(Length::Fill);
                let mut c = column::with_capacity(16).spacing(1);
                let all = self.suited(q);
                let unmade = self.unmade(q);
                if all.is_empty() && unmade.is_none() {
                    c = c.push(quiet(look, tr("Ingen mapp passar.", "No folder fits.")));
                }
                let none = all.is_empty();
                for (i, f) in all.into_iter().enumerate() {
                    let r = row::with_capacity(2)
                        .push(art::icon(crate::view::role_icon(f.role), 17))
                        .push(line(f.words()))
                        .spacing(12)
                        .align_y(Vertical::Center);
                    c = c.push(
                        button::custom(r)
                            .padding([9, 12])
                            .width(Length::Fill)
                            .class(look.flat(i == 0, look.m))
                            .on_press(Message::MoveInto(f.id)),
                    );
                }
                if let Some(m) = unmade {
                    let r = row::with_capacity(2)
                        .push(art::icon("list-add-symbolic", 17))
                        .push(line(format!("{}: {}", tr("Skapa mappen", "Make the folder"), q.trim())))
                        .spacing(12)
                        .align_y(Vertical::Center);
                    c = c.push(button::custom(r).padding([9, 12]).width(Length::Fill).class(look.flat(none, look.m)).on_press(say(m)));
                }
                let mut c = column::with_capacity(4)
                    .push(title(tr("Flytta till", "Move to")))
                    .push(f)
                    .push(container(scroll(c)).max_height(380.0))
                    .spacing(12);
                if let Some(a) = always {
                    let words = format!("{} {}", tr("Gör alltid så med mejl från", "Always do so with mail from"), a.email);
                    let words = text::body(words).size(13.5).wrapping(Wrapping::WordOrGlyph).width(Length::Fill);
                    let b = checkbox(a.on).on_toggle(|on| say(DialogMessage::Always(on)));
                    c = c.push(row::with_capacity(2).push(b).push(words).spacing(10).align_y(Vertical::Center));
                }
                (c.into(), 420.0)
            }
            Dialog::Link(to, doubts, suspect) => {
                let mut c = column::with_capacity(6).push(title(tr("Vill du öppna länken?", "Do you want to open the link?"))).spacing(12);
                if *suspect {
                    c = c.push(plate(
                        look,
                        look.danger,
                        "kuvert:danger",
                        tr(
                            "Mejlet den står i ser inte äkta ut. Logga aldrig in någonstans den vägen.",
                            "The message it is in does not look genuine. Never log in anywhere that way.",
                        )
                        .into(),
                        None,
                    ));
                }
                for d in doubts {
                    let ink = if d.serious() { look.danger } else { look.warn };
                    c = c.push(plate(look, ink, "dialog-warning-symbolic", d.words(), None));
                }
                c = c.push(quiet(look, tr("Den leder hit:", "It leads here:")));
                c = c.push(
                    container(text::monotext(to.as_str()).size(13).wrapping(Wrapping::Glyph))
                        .padding([10, 12])
                        .width(Length::Fill)
                        .class(look.plate(look.hover, look.m)),
                );
                let r = row::with_capacity(4)
                    .push(act(look, None, tr("Avbryt", "Cancel"), true, Some(say(DialogMessage::Close))))
                    .push(fill())
                    .push(act(look, None, tr("Kopiera", "Copy"), false, Some(say(DialogMessage::Copy(to.clone())))))
                    .push(act(look, None, tr("Öppna ändå", "Open anyway"), false, Some(say(DialogMessage::Open(to.clone())))))
                    .spacing(8);
                (c.push(r).into(), 560.0)
            }
            Dialog::RiskyFile(_, _, name) => {
                let risky = files::risky(name);
                let words = match (risky, sv()) {
                    (true, true) => format!(
                        "{name} är ett program eller kan starta ett. Kuvert öppnar inte sådana. Du kan spara filen, men öppna den bara om du väntade dig den och vet vem den kommer från."
                    ),
                    (true, false) => format!(
                        "{name} is a program or can start one. Kuvert does not open such files. You can save it, but only open it if you expected it and know who it is from."
                    ),
                    (false, true) => format!("Kuvert känner inte igen filer som {name} och öppnar dem inte härifrån. Du kan spara filen."),
                    (false, false) => {
                        format!("Kuvert does not know files like {name}, and does not open them from here. You can save the file.")
                    }
                };
                (
                    if risky {
                        question(
                            look,
                            tr("Filen kan vara farlig", "The file may be dangerous"),
                            words,
                            tr("Spara ändå", "Save anyway"),
                            true,
                        )
                    } else {
                        question(look, tr("Okänd sorts fil", "Unknown kind of file"), words, tr("Spara", "Save"), false)
                    },
                    480.0,
                )
            }
            Dialog::DeleteForever(t, _, more) => {
                let n = t.len();
                let words = if sv() {
                    format!("{n} samtal tas bort för alltid, här och på servern. Det går inte att ångra.")
                } else {
                    format!("{n} conversations are deleted for good, here and on the server. This cannot be undone.")
                };
                let words = if *more {
                    let rest = tr(
                        "Äldre mejl som inte har hämtats ligger kvar på servern.",
                        "Older messages that have not been fetched stay on the server.",
                    );
                    format!("{words} {rest}")
                } else {
                    words
                };
                (question(look, tr("Ta bort för alltid?", "Delete for good?"), words, tr("Ta bort", "Delete"), true), 460.0)
            }
            Dialog::Unsubscribe(m) => {
                let u = &m.head.unsubscribe;
                let from = m.head.from.short();
                let sure = m.head.auth == Auth::Pass;
                let how = match u.mail.as_deref().and_then(Draft::leave) {
                    _ if sure && u.one_click.is_some() => tr(
                        "Kuvert ber avsändarens server att sluta. Avsändaren får veta att adressen används.",
                        "Kuvert asks the sender's server to stop. The sender gets to know that the address is in use.",
                    )
                    .to_string(),
                    Some(d) if sure && sv() => {
                        format!("Kuvert skickar ett mejl från dig till {} med ämnet ”{}”, som ber avsändaren att sluta.", d.to, d.subject)
                    }
                    Some(d) if sure => {
                        format!("Kuvert sends a message from you to {} with the subject “{}”, that asks the sender to stop.", d.to, d.subject)
                    }
                    Some(_) => tr(
                        "Det är inte säkert vem som har skickat mejlet. Du får se svaret innan det skickas. Är det skräppost är det bättre att markera det som skräp: då får avsändaren inte veta att adressen används.",
                        "It is not certain who sent the message. You get to see the answer before it is sent. If it is spam, it is better to mark it as such: then the sender does not get to know that the address is in use.",
                    )
                    .into(),
                    None => tr(
                        "Avsändaren har en sida för det, som öppnas i webbläsaren.",
                        "The sender has a page for it, which opens in the browser.",
                    )
                    .into(),
                };
                let head = if sv() { format!("Avanmäla från {from}?") } else { format!("Unsubscribe from {from}?") };
                (question(look, &head, how, tr("Avanmäl", "Unsubscribe"), false), 460.0)
            }
            Dialog::SendAnyway(doubts, at) => {
                let mut c = column::with_capacity(4).push(title(tr("Skicka ändå?", "Send anyway?"))).spacing(12);
                for d in doubts {
                    c = c.push(plate(look, look.warn, "dialog-warning-symbolic", d.clone(), None));
                }
                let r = row::with_capacity(3)
                    .push(fill())
                    .push(act(look, None, tr("Ändra", "Go back"), true, Some(say(DialogMessage::Close))))
                    .push(act(look, None, tr("Skicka", "Send"), false, Some(Message::Write(WriteMessage::SendAnyway(*at)))))
                    .spacing(8);
                (c.push(r).into(), 460.0)
            }
            Dialog::Picture(id, i, name, p) => {
                let e = cosmic::iced::widget::image(p.handle.clone()).content_fit(cosmic::iced::ContentFit::ScaleDown);
                // The words below it are to be seen too
                let e = container(container(e).max_height(520.0)).center_x(Length::Fill);
                let m = |m: ReaderMessage| Some(Message::Reader(m));
                let r = row::with_capacity(4)
                    .push(line(name.as_str()).width(Length::Fill))
                    .push(act(look, None, tr("Öppna i bildvisaren", "Open in the viewer"), false, m(ReaderMessage::OpenFile(*id, *i))))
                    .push(act(look, None, tr("Spara", "Save"), false, m(ReaderMessage::SaveFile(*id, *i))))
                    .push(act(look, None, tr("Stäng", "Close"), true, Some(say(DialogMessage::Close))))
                    .spacing(8)
                    .align_y(Vertical::Center);
                (column::with_capacity(2).push(e).push(r).spacing(14).into(), 860.0)
            }
            Dialog::Words(id, i, name, words) => {
                let all = container(text::body(words.as_str()).wrapping(Wrapping::WordOrGlyph)).padding([0, 14, 0, 0]);
                let note = tr("Bara texten. Bilder och utseende visas inte.", "Only the text. Pictures and looks are not shown.");
                let m = |m: ReaderMessage| Some(Message::Reader(m));
                let r = row::with_capacity(5)
                    .push(act(look, None, tr("Öppna filen", "Open the file"), false, m(ReaderMessage::OpenFile(*id, *i))))
                    .push(act(look, None, tr("Spara", "Save"), false, m(ReaderMessage::SaveFile(*id, *i))))
                    .push(act(look, None, tr("Kopiera", "Copy"), false, Some(say(DialogMessage::Copy(words.clone())))))
                    .push(fill())
                    .push(act(look, None, tr("Stäng", "Close"), true, Some(say(DialogMessage::Close))))
                    .spacing(8);
                let c = column::with_capacity(4)
                    .push(title(name))
                    .push(quiet(look, note))
                    .push(container(scroll(all)).max_height(480.0))
                    .push(r)
                    .spacing(12);
                (c.into(), 720.0)
            }
            Dialog::Template(name) | Dialog::Search(name) | Dialog::Group(name, _) => {
                let (head, about) = match d {
                    Dialog::Search(_) => (
                        tr("Spara sökningen", "Keep the search"),
                        tr("Den läggs i sidlisten, ovanför kontona.", "It is put in the sidebar, above the accounts.").to_string(),
                    ),
                    Dialog::Group(_, all) => (tr("Spara som grupp", "Save as a group"), crate::write::who(all)),
                    _ => (
                        tr("Spara som mall", "Save as a template"),
                        tr(
                            "Orden i mejlet sparas, utan signatur. En mall med samma namn byts ut.",
                            "The words of the message are kept, without the signature. A template with the same name is replaced.",
                        )
                        .to_string(),
                    ),
                };
                let f = text_input::text_input(tr("Namn", "Name"), name.as_str())
                    .id(field())
                    .on_input(|s| say(DialogMessage::Input(s)))
                    .on_submit(|_| say(DialogMessage::Submit))
                    .width(Length::Fill);
                let ok = (!name.trim().is_empty()).then(|| say(DialogMessage::Submit));
                let r = row::with_capacity(3)
                    .push(fill())
                    .push(act(look, None, tr("Avbryt", "Cancel"), false, Some(say(DialogMessage::Close))))
                    .push(act(look, None, tr("Spara", "Save"), true, ok))
                    .spacing(8);
                let c = column::with_capacity(4).push(title(head)).push(quiet(look, about)).push(f).push(r).spacing(12);
                (c.into(), 420.0)
            }
            Dialog::LogOut(a) => {
                let words = if sv() {
                    format!(
                        "Mejlen från {} tas bort från den här datorn, även utkast och det som väntar på att skickas. På servern finns de kvar.",
                        a.email
                    )
                } else {
                    format!(
                        "The mail from {} is removed from this computer, also drafts and what is waiting to be sent. It stays on the server.",
                        a.email
                    )
                };
                (question(look, tr("Logga ut?", "Log out?"), words, tr("Logga ut", "Log out"), true), 480.0)
            }
        };
        (container(e).padding(22).width(Length::Fill).into(), width)
    }

    #[allow(clippy::too_many_lines)]
    fn settings_view(&self, look: Look) -> Element<'_, Message> {
        let c = &self.config;
        let mut all = column::with_capacity(24).spacing(10).width(Length::Fill);
        all = all.push(part(look, tr("Konton", "Accounts")));
        for a in &self.accounts {
            let names = column::with_capacity(2)
                .push(line(a.email.as_str()))
                .push(small(a.provider.name()).class(color(look.dim)))
                .width(Length::Fill);
            let r = row::with_capacity(4)
                .push(dot(art::account_color(a.color), 13.0))
                .push(names)
                .push(act(look, None, tr("Ändra", "Edit"), false, Some(say(DialogMessage::Edit(a.id)))))
                .push(act(look, None, tr("Logga ut", "Log out"), false, Some(say(DialogMessage::LogOut(a.id)))))
                .spacing(10)
                .align_y(Vertical::Center);
            all = all.push(r);
        }
        all = all.push(row::with_capacity(1).push(act(
            look,
            Some("list-add-symbolic"),
            Cmd::Login.title(),
            false,
            Some(Message::Do(Cmd::Login)),
        )));

        all = all.push(part(look, tr("Läsa och skriva", "Reading and writing")));
        let set = |s: Setting| say(DialogMessage::Set(s));
        let on = move |label: &'static str, more: &'static str, v: bool, f: fn(bool) -> Setting| {
            setting(look, label, more, toggler(v).on_toggle(move |b| set(f(b))).into())
        };
        all = all.push(on(
            tr("Dela upp inkorgen", "Part the inbox"),
            tr(
                "Mejl från människor för sig, notiser och nyhetsbrev för sig.",
                "Mail from people by itself, notices and newsletters by themselves.",
            ),
            c.split,
            Setting::Split,
        ));
        all = all.push(on(
            tr("Stavningskontroll", "Spelling"),
            tr(
                "Felstavade ord får en annan färg. Tryck på ett för förslag. Datorns ordlistor används, och inget lämnar datorn.",
                "Words that are spelled wrong get another colour. Press one for suggestions. The computer's dictionaries are used, and nothing leaves it.",
            ),
            c.spelling,
            Setting::Spelling,
        ));
        all = all.push(on(
            tr("Tätare lista", "A denser list"),
            tr("Avsändare och ämne, men inte början av mejlet.", "The sender and the subject, without the first words."),
            c.dense,
            Setting::Dense,
        ));
        let mut undo = row::with_capacity(5).spacing(2);
        for n in [0, 5, 10, 20, 30] {
            undo = undo.push(choice(
                look,
                if n == 0 { tr("Av", "Off").into() } else { format!("{n} s") },
                c.undo_seconds == n,
                set(Setting::Undo(n)),
            ));
        }
        all = all.push(setting(
            look,
            tr("Ångra skickat", "Undo send"),
            tr("Så länge väntar ett mejl innan det går iväg.", "So long a message waits before it leaves."),
            undo.into(),
        ));
        all = all.push(on(
            tr("En bokstav räcker", "One letter is enough"),
            tr("e arkiverar, r svarar, j och k bläddrar, som i Gmail.", "e archives, r replies, j and k step, as in Gmail."),
            c.letter_keys,
            Setting::Letters,
        ));
        all = all.push(on(
            tr("Öppna nästa direkt", "Open the next at once"),
            tr(
                "När ett samtal är arkiverat eller borttaget. Annars visas listan.",
                "When a conversation is archived or thrown away. Otherwise the list is shown.",
            ),
            c.open_next,
            Setting::OpenNext,
        ));
        let mut told = row::with_capacity(3).spacing(2);
        for (words, on, dear) in
            [(tr("Av", "Off"), false, false), (tr("Favoriter", "Favourites"), true, true), (tr("Alla", "All"), true, false)]
        {
            let now = c.notify == on && (!on || c.notify_dear == dear);
            told = told.push(choice(look, words, now, set(Setting::Notify(on, dear))));
        }
        all = all.push(setting(
            look,
            tr("Aviseringar", "Notifications"),
            tr(
                "När det kommer mejl, men aldrig för nyhetsbrev. Tryck på en avsändares bild för att göra den till favorit.",
                "When mail arrives, but never for newsletters. Press the picture of a sender to make it a favourite.",
            ),
            told.into(),
        ));
        all = all.push(on(
            tr("Fortsätt i bakgrunden", "Go on in the background"),
            tr(
                "Mejl hämtas och skickas även när fönstret är stängt. Ctrl+Q avslutar helt.",
                "Mail is fetched and sent though the window is closed. Ctrl+Q ends it all.",
            ),
            c.background,
            Setting::Background,
        ));
        if c.background {
            all = all.push(on(
                tr("Starta med datorn", "Start with the computer"),
                tr(
                    "Kuvert börjar hämta mejl när du loggar in, utan att visa sig.",
                    "Kuvert begins to fetch mail when you log in, without showing itself.",
                ),
                self.autostart,
                Setting::Autostart,
            ));
        }
        all = all.push(on(
            tr("Öppna mejladresser här", "Open mail addresses here"),
            tr(
                "När du trycker på en mejladress på en webbsida eller i ett annat program.",
                "When you press a mail address on a web page or in another program.",
            ),
            self.standard,
            Setting::Standard,
        ));

        if self.panel.installed {
            all = all.push(part(look, tr("AI-agenten", "The AI agent")));
            let now = match Setup::load() {
                Ok(s) => match (s.provider, sv()) {
                    (None, true) => "Nu svarar en modell på den här datorn.".to_string(),
                    (None, false) => "A model on this computer answers now.".to_string(),
                    (Some(p), true) => format!("Nu svarar {p}. Det är inställt för hela datorn, i /etc/ai/agent.toml."),
                    (Some(p), false) => format!("{p} answers now. It is set for the whole computer, in /etc/ai/agent.toml."),
                },
                Err(e) => e,
            };
            all = all.push(quiet(look, now));
            all = all.push(on(
                tr("Bara på den här datorn", "Only on this computer"),
                tr("Agenten får bara läsa mejl när modellen körs lokalt.", "The agent may only read mail when the model runs here."),
                c.agent_only_here,
                Setting::OnlyHere,
            ));
            if c.agent_reader.is_some() {
                all = all.push(setting(
                    look,
                    tr("Ditt godkännande", "Your approval"),
                    tr("Kuvert frågar igen innan något mejl läses.", "Kuvert asks again before any mail is read."),
                    act(look, None, tr("Ta tillbaka", "Take back"), false, Some(set(Setting::AskAgain))),
                ));
            }
        }

        let x = |m| icon_button(look, "window-close-symbolic", tr("Ta bort", "Remove").into(), false, Some(say(m)));
        if !self.groups.is_empty() {
            all = all.push(part(look, tr("Grupper", "Groups")));
            for g in &self.groups {
                let names = column::with_capacity(2)
                    .push(line(g.name.as_str()))
                    .push(small(crate::write::who(&parse_list(&g.body))).class(color(look.dim)))
                    .width(Length::Fill);
                all = all.push(row::with_capacity(2).push(names).push(x(DialogMessage::DropGroup(g.id))).align_y(Vertical::Center));
            }
        }
        if !self.templates.is_empty() {
            all = all.push(part(look, tr("Mallar", "Templates")));
            for t in &self.templates {
                let names = column::with_capacity(2)
                    .push(line(t.name.as_str()))
                    .push(small(t.body.lines().next().unwrap_or_default()).wrapping(Wrapping::None).class(color(look.dim)))
                    .width(Length::Fill);
                all = all.push(row::with_capacity(2).push(names).push(x(DialogMessage::DropTemplate(t.id))).align_y(Vertical::Center));
            }
        }
        if !self.rules.is_empty() {
            all = all.push(part(look, tr("Går alltid till en mapp", "Always goes to a folder")));
            for (account, email, folder) in &self.rules {
                let to = self.folders.iter().find(|f| f.id == *folder).map_or("", |f| f.words());
                let names = column::with_capacity(2)
                    .push(line(email.as_str()))
                    .push(small(to).wrapping(Wrapping::None).class(color(look.dim)))
                    .width(Length::Fill);
                let gone = x(DialogMessage::DropRule(*account, email.clone()));
                all = all.push(row::with_capacity(2).push(names).push(gone).align_y(Vertical::Center));
            }
        }
        if !self.blocked.is_empty() {
            all = all.push(part(look, tr("Blockerade avsändare", "Blocked senders")));
            for a in &self.blocked {
                let who = line(a.full()).width(Length::Fill);
                all = all.push(row::with_capacity(2).push(who).push(x(DialogMessage::Unblock(a.email.clone()))).align_y(Vertical::Center));
            }
        }
        if !c.words.is_empty() {
            all = all.push(part(look, tr("Dina egna ord", "Your own words")));
            for w in &c.words {
                let word = line(w.as_str()).width(Length::Fill);
                all = all.push(row::with_capacity(2).push(word).push(x(DialogMessage::ForgetWord(w.clone()))).align_y(Vertical::Center));
            }
        }
        if !c.pictures_from.is_empty() {
            all = all.push(part(look, tr("Bilder hämtas alltid från", "Pictures are always fetched from")));
            for p in &c.pictures_from {
                let x = icon_button(
                    look,
                    "window-close-symbolic",
                    tr("Ta bort", "Remove").into(),
                    false,
                    Some(say(DialogMessage::ForgetPictures(p.clone()))),
                );
                all = all.push(row::with_capacity(2).push(line(p.as_str()).width(Length::Fill)).push(x).align_y(Vertical::Center));
            }
        }

        all = all.push(part(look, tr("Programmets id", "The program's ID")));
        all = all.push(quiet(
            look,
            tr(
                "Det som Google och Microsoft känner Kuvert på. Behövs en gång för varje.",
                "What Google and Microsoft know Kuvert by. Needed once for each.",
            ),
        ));
        let mut r = row::with_capacity(2).spacing(8);
        for p in Provider::ALL {
            r = r.push(act(look, None, p.name(), false, Some(Message::Login(LoginMessage::Setup(p)))));
        }
        all = all.push(r);
        all = all.push(gap(1.0, 4.0)).push(quiet(look, format!("Kuvert {} · GPL-3.0-or-later", env!("CARGO_PKG_VERSION"))));
        let head = row::with_capacity(2)
            .push(title(Cmd::Settings.title()))
            .push(icon_button(look, "window-close-symbolic", tr("Stäng", "Close").into(), false, Some(say(DialogMessage::Close))))
            .align_y(Vertical::Center);
        column::with_capacity(2)
            .push(head)
            .push(container(scroll(container(all).padding([0, 14, 0, 0]))).max_height(600.0))
            .spacing(6)
            .into()
    }
}

/// A line in a list that can be pressed.
fn pressed<'a>(look: Look, icon: &'static str, words: &'a str, more: String, m: Message) -> Element<'a, Message> {
    let r = row::with_capacity(3)
        .push(tinted(icon, 18, look.dim))
        .push(line(words).width(Length::Fill))
        .push(small(more).width(Length::Shrink).class(color(look.dim)))
        .spacing(12)
        .align_y(Vertical::Center);
    button::custom(r).padding([8, 10]).width(Length::Fill).class(look.flat(false, look.m)).on_press(m).into()
}

fn title<'a>(s: impl Into<std::borrow::Cow<'a, str>> + 'a) -> Element<'a, Message> {
    text::title4(s).font(cosmic::font::semibold()).width(Length::Fill).into()
}

fn part<'a>(look: Look, s: &'static str) -> Element<'a, Message> {
    container(small(s).font(cosmic::font::semibold()).class(color(look.accent_text))).padding([14, 0, 0, 0]).into()
}

fn setting<'a>(look: Look, label: &'static str, more: &'static str, e: Element<'a, Message>) -> Element<'a, Message> {
    let words = column::with_capacity(2).push(text::body(label)).push(quiet(look, more)).spacing(1).width(Length::Fill);
    row::with_capacity(2).push(words).push(e).spacing(16).align_y(Vertical::Center).into()
}

fn question<'a>(look: Look, head: &str, body: String, ok: &'static str, danger: bool) -> Element<'a, Message> {
    let (c, ink) = if danger { (Color::from_rgb8(0xC8, 0x32, 0x3C), Color::WHITE) } else { (look.accent, look.on_accent) };
    let ok = button::custom(line(ok).width(Length::Shrink).font(cosmic::font::semibold()))
        .padding([8, 16])
        .class(look.colored(c, mix(c, look.text, 0.15), mix(c, look.text, 0.25), ink, look.m))
        .on_press(say(DialogMessage::Submit));
    let r = row::with_capacity(3)
        .push(fill())
        .push(act(look, None, tr("Avbryt", "Cancel"), false, Some(say(DialogMessage::Close))))
        .push(ok)
        .spacing(8);
    column::with_capacity(3)
        .push(title(head.to_string()))
        .push(text::body(body).wrapping(Wrapping::WordOrGlyph).class(color(look.dim)))
        .push(r)
        .spacing(14)
        .into()
}

fn account_view(look: Look, e: &Edited) -> Element<'_, Message> {
    let name = text_input::text_input("", e.account.name.as_str()).on_input(|s| say(DialogMessage::Name(s))).width(Length::Fill);
    let aliases = text_input::text_input(tr("info@exempel.se", "info@example.com"), e.account.aliases.as_str())
        .on_input(|s| say(DialogMessage::Aliases(s)))
        .width(Length::Fill);
    let rules = if e.account.provider == Provider::Google {
        tr(
            "Lägg först till dem i Gmail under Inställningar > Konton > Skicka e-post som. Annars byter Gmail till kontots egen adress.",
            "First add them in Gmail under Settings > Accounts > Send mail as. Otherwise Gmail changes them to the account's own address.",
        )
    } else {
        tr(
            "Lägg först till dem som alias för Microsoft-kontot. Annars tar Microsoft inte emot mejlet.",
            "First add them as aliases of the Microsoft account. Otherwise Microsoft does not take the message.",
        )
    };
    let mut colours = row::with_capacity(art::COLORS.len()).spacing(6);
    for n in 0..art::COLORS.len() {
        let mark: Element<'_, Message> =
            if e.account.color == n { tinted("object-select-symbolic", 14, Color::WHITE) } else { gap(1.0, 1.0) };
        let c = container(mark).center(26.0).class(look.plate(art::account_color(n), 13.0));
        colours = colours.push(button::custom(c).padding(0).class(look.flat(false, 13.0)).on_press(say(DialogMessage::Colour(n))));
    }
    let editor = cosmic::widget::text_editor::TextEditor::new(&e.signature)
        .height(110.0)
        .padding(10)
        .style(crate::reader::paper(look))
        .on_action(|a| say(DialogMessage::Signature(a)));
    column::with_capacity(11)
        .push(title(e.account.email.as_str()))
        .push(quiet(look, tr("Ditt namn, som andra ser det", "Your name, as others see it")))
        .push(name)
        .push(quiet(look, tr("Fler adresser du skickar från, med komma mellan", "More addresses that you send from, with commas between")))
        .push(aliases)
        .push(quiet(look, rules))
        .push(quiet(look, tr("Färg", "Colour")))
        .push(colours)
        .push(quiet(look, tr("Signatur", "Signature")))
        .push(container(editor).class(look.framed(look.raised()[0], look.m, look.line, 1.0)))
        .push(row::with_capacity(2).push(fill()).push(act(look, None, tr("Klar", "Done"), true, Some(say(DialogMessage::EditDone)))))
        .spacing(10)
        .into()
}

fn keys_view<'a>(look: Look) -> Element<'a, Message> {
    let key = |s: &'static str| -> Element<'a, Message> {
        if s.is_empty() {
            return gap(1.0, 1.0);
        }
        container(small(s).size(11.5).width(Length::Shrink)).padding([2, 8]).class(look.framed(look.hover, look.s, look.line, 1.0)).into()
    };
    let all: Vec<Cmd> = Cmd::ALL.into_iter().filter(|c| c.keys() != ("", "")).collect();
    let mut both = row::with_capacity(2).spacing(28);
    for half in all.chunks(all.len().div_ceil(2)) {
        let mut c = column::with_capacity(half.len()).spacing(6).width(Length::Fill);
        for cmd in half {
            let (always, letter) = cmd.keys();
            c = c.push(
                row::with_capacity(3)
                    .push(line(cmd.title()).size(13.5).width(Length::Fill))
                    .push(key(always))
                    .push(container(key(letter)).width(64.0))
                    .spacing(8)
                    .align_y(Vertical::Center),
            );
        }
        both = both.push(c);
    }
    let mut send = row::with_capacity(4).spacing(16);
    for (words, keys) in [
        (tr("Skicka", "Send"), "Ctrl+Enter"),
        (tr("Skicka och arkivera", "Send and archive"), "Ctrl+Shift+Enter"),
        (tr("Ångra det skrivna", "Undo what was written"), "Ctrl+Z"),
        (tr("Fet, kursiv", "Bold, italic"), "Ctrl+B, I"),
    ] {
        let one = row::with_capacity(2).push(line(words).size(13.5).width(Length::Shrink)).push(key(keys));
        send = send.push(one.spacing(8).align_y(Vertical::Center));
    }
    let search = tr(
        "Sök med från: till: med: ämne: har:bilaga är:oläst är:stjärnmärkt är:favorit efter:2026-01-31 före:2026-12-31 äldre:6m nyare:2v i:skickat i:papperskorgen större:5M. Citattecken håller ihop ord, och ett minus först utesluter: -från:bo",
        "Search with from: to: with: subject: has:attachment is:unread is:starred is:favourite after:2026-01-31 before:2026-12-31 older:6m newer:2w in:sent in:trash larger:5M. Quotes keep words together, and a minus first leaves out: -from:bo",
    );
    column::with_capacity(4)
        .push(title(Cmd::Keys.title()))
        .push(container(scroll(container(both).padding([0, 14, 0, 0]))).max_height(500.0))
        .push(send.wrap())
        .push(quiet(look, search))
        .spacing(14)
        .into()
}
