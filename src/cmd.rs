//! Everything that can be done, with its name, sign and keys. The letters are
//! those of Gmail, which many hands know already.

use cosmic::iced::keyboard::key::Named;
use cosmic::iced::keyboard::{Key, Modifiers};
use kuvert_core::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Write,
    Reply,
    ReplyAll,
    Forward,
    Archive,
    ToInbox,
    Delete,
    Spam,
    Star,
    Read,
    Unread,
    Snooze,
    Mute,
    Block,
    MoveTo,
    Print,
    Undo,
    Next,
    Previous,
    NextLetter,
    LastLetter,
    Open,
    Back,
    Choose,
    ChooseAll,
    Find,
    FindHere,
    Palette,
    Agent,
    Summary,
    Replies,
    Translate,
    Check,
    Events,
    Brief,
    Waiting,
    Silent,
    Tidy,
    Sync,
    Lists,
    OnlyUnread,
    NextTab,
    Sidebar,
    Larger,
    Smaller,
    UsualSize,
    Inbox,
    Starred,
    Snoozed,
    Sent,
    Drafts,
    Files,
    Archived,
    Spammed,
    Trash,
    Login,
    Settings,
    Keys,
    Quit,
}

impl Cmd {
    pub const ALL: [Self; 59] = [
        Self::Write,
        Self::Reply,
        Self::ReplyAll,
        Self::Forward,
        Self::Archive,
        Self::ToInbox,
        Self::Delete,
        Self::Spam,
        Self::Star,
        Self::Read,
        Self::Unread,
        Self::Snooze,
        Self::Mute,
        Self::Block,
        Self::MoveTo,
        Self::Print,
        Self::Undo,
        Self::Next,
        Self::Previous,
        Self::NextLetter,
        Self::LastLetter,
        Self::Open,
        Self::Back,
        Self::Choose,
        Self::ChooseAll,
        Self::Find,
        Self::FindHere,
        Self::Palette,
        Self::Agent,
        Self::Summary,
        Self::Replies,
        Self::Translate,
        Self::Check,
        Self::Events,
        Self::Brief,
        Self::Waiting,
        Self::Silent,
        Self::Tidy,
        Self::Sync,
        Self::Lists,
        Self::OnlyUnread,
        Self::NextTab,
        Self::Sidebar,
        Self::Larger,
        Self::Smaller,
        Self::UsualSize,
        Self::Inbox,
        Self::Starred,
        Self::Snoozed,
        Self::Sent,
        Self::Drafts,
        Self::Files,
        Self::Archived,
        Self::Spammed,
        Self::Trash,
        Self::Login,
        Self::Settings,
        Self::Keys,
        Self::Quit,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Write => tr("Nytt mejl", "New message"),
            Self::Reply => tr("Svara", "Reply"),
            Self::ReplyAll => tr("Svara alla", "Reply all"),
            Self::Forward => tr("Vidarebefordra", "Forward"),
            Self::Archive => tr("Arkivera", "Archive"),
            Self::ToInbox => tr("Flytta till inkorgen", "Move to the inbox"),
            Self::Delete => tr("Ta bort", "Delete"),
            Self::Spam => tr("Skräppost", "Spam"),
            Self::Star => tr("Stjärnmärk", "Star"),
            Self::Read => tr("Markera som läst", "Mark as read"),
            Self::Unread => tr("Markera som oläst", "Mark as unread"),
            Self::Snooze => tr("Snooza", "Snooze"),
            Self::Mute => tr("Tysta samtalet", "Mute the conversation"),
            Self::Block => tr("Blockera avsändaren", "Block the sender"),
            Self::MoveTo => tr("Flytta till mapp", "Move to folder"),
            Self::Print => tr("Skriv ut samtalet", "Print the conversation"),
            Self::Undo => tr("Ångra", "Undo"),
            Self::Next => tr("Nästa", "Next"),
            Self::Previous => tr("Föregående", "Previous"),
            Self::NextLetter => tr("Nästa mejl i samtalet", "Next message in the conversation"),
            Self::LastLetter => tr("Förra mejlet i samtalet", "Previous message in the conversation"),
            Self::Open => tr("Öppna", "Open"),
            Self::Back => tr("Tillbaka", "Back"),
            Self::Choose => tr("Markera", "Select"),
            Self::ChooseAll => tr("Markera alla", "Select all"),
            Self::FindHere => tr("Sök i samtalet", "Search in the conversation"),
            Self::Find => tr("Sök", "Search"),
            Self::Palette => tr("Allt i ett fält", "Everything in one field"),
            Self::Agent => tr("AI-agenten", "The AI agent"),
            Self::Summary => tr("Sammanfatta", "Summarise"),
            Self::Replies => tr("Föreslå svar", "Suggest replies"),
            Self::Translate => tr("Översätt", "Translate"),
            Self::Check => tr("Är det äkta?", "Is it genuine?"),
            Self::Events => tr("Till kalendern", "To the calendar"),
            Self::Brief => tr("Dagens post i korthet", "The day's mail in short"),
            Self::Waiting => tr("Vem väntar på svar?", "Who waits for an answer?"),
            Self::Silent => tr("Vem har inte svarat mig?", "Who has not answered me?"),
            Self::Tidy => tr("Städa inkorgen", "Tidy the inbox"),
            Self::Sync => tr("Hämta mejl", "Get mail"),
            Self::OnlyUnread => tr("Visa bara olästa", "Show only unread"),
            Self::NextTab => tr("Nästa flik", "Next tab"),
            Self::Sidebar => tr("Sidofältet", "The sidebar"),
            Self::Larger => tr("Större text i mejlen", "Larger text in the messages"),
            Self::Smaller => tr("Mindre text i mejlen", "Smaller text in the messages"),
            Self::UsualSize => tr("Vanlig textstorlek", "The usual text size"),
            Self::Inbox => tr("Inkorgen", "Inbox"),
            Self::Starred => tr("Stjärnmärkt", "Starred"),
            Self::Snoozed => tr("Snoozat", "Snoozed"),
            Self::Sent => tr("Skickat", "Sent"),
            Self::Drafts => tr("Utkast", "Drafts"),
            Self::Files => tr("Bilagor", "Attachments"),
            Self::Archived => tr("Arkivet", "Archive"),
            Self::Spammed => tr("Skräpposten", "Spam"),
            Self::Trash => tr("Papperskorgen", "Trash"),
            Self::Login => tr("Lägg till konto", "Add account"),
            Self::Lists => tr("Prenumerationer", "Subscriptions"),
            Self::Settings => tr("Inställningar", "Settings"),
            Self::Keys => tr("Kortkommandon", "Keyboard shortcuts"),
            Self::Quit => tr("Avsluta", "Quit"),
        }
    }

    pub fn is_agent(self) -> bool {
        matches!(
            self,
            Self::Agent
                | Self::Summary
                | Self::Replies
                | Self::Translate
                | Self::Check
                | Self::Events
                | Self::Brief
                | Self::Waiting
                | Self::Silent
                | Self::Tidy
        )
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Write => "kuvert:write",
            Self::Reply => "kuvert:reply",
            Self::ReplyAll => "kuvert:reply-all",
            Self::Forward => "kuvert:forward",
            Self::Archive | Self::Archived => "kuvert:archive",
            Self::ToInbox | Self::Inbox => "kuvert:inbox",
            Self::Delete | Self::Trash => "user-trash-symbolic",
            Self::Spam | Self::Spammed => "kuvert:spam",
            Self::Star | Self::Starred => "kuvert:star",
            Self::Read => "kuvert:mail-open",
            Self::Unread | Self::OnlyUnread => "kuvert:mail",
            Self::Snooze | Self::Snoozed => "kuvert:snooze",
            Self::Mute => "kuvert:mute",
            Self::Block => "kuvert:block",
            Self::MoveTo => "folder-symbolic",
            Self::Print => "document-print-symbolic",
            Self::Undo => "edit-undo-symbolic",
            Self::Next => "pan-down-symbolic",
            Self::Previous => "pan-up-symbolic",
            Self::NextLetter => "pan-down-symbolic",
            Self::LastLetter => "pan-up-symbolic",
            Self::Open | Self::NextTab => "go-next-symbolic",
            Self::Back => "go-previous-symbolic",
            Self::Choose | Self::ChooseAll => "object-select-symbolic",
            Self::Find | Self::FindHere => "system-search-symbolic",
            Self::Palette | Self::Keys => "input-keyboard-symbolic",
            Self::Agent | Self::Summary | Self::Replies | Self::Brief | Self::Waiting | Self::Silent | Self::Tidy => "kuvert:agent",
            Self::Translate => "kuvert:translate",
            Self::Check => "kuvert:shield",
            Self::Events => "kuvert:calendar",
            Self::Sync => "view-refresh-symbolic",
            Self::Sidebar => "kuvert:sidebar",
            Self::Larger => "kuvert:larger",
            Self::Smaller => "kuvert:smaller",
            Self::UsualSize => "kuvert:usual",
            Self::Sent => "kuvert:sent",
            Self::Drafts => "edit-symbolic",
            Self::Files => "kuvert:clip",
            Self::Login => "list-add-symbolic",
            Self::Lists => "kuvert:lists",
            Self::Settings => "emblem-system-symbolic",
            Self::Quit => "window-close-symbolic",
        }
    }

    /// Those that always work, and the single letter.
    pub fn keys(self) -> (&'static str, &'static str) {
        match self {
            Self::Write => ("Ctrl+N", "c"),
            Self::Reply => ("Ctrl+R", "r"),
            Self::ReplyAll => ("Ctrl+Shift+R", "a"),
            Self::Forward => ("Ctrl+Shift+F", "f"),
            Self::Archive => ("Ctrl+E", "e"),
            Self::Delete => ("Delete", "#"),
            Self::Spam => ("", "!"),
            Self::Star => ("Ctrl+D", "s"),
            Self::Read => ("", "Shift+I"),
            Self::Unread => ("Ctrl+U", "Shift+U"),
            Self::Snooze => ("Ctrl+B", "b"),
            Self::Mute => ("", "m"),
            Self::MoveTo => ("Ctrl+Shift+V", "v"),
            Self::Print => ("Ctrl+P", ""),
            Self::Undo => ("Ctrl+Z", "z"),
            Self::Next => ("↓", "j"),
            Self::Previous => ("↑", "k"),
            Self::NextLetter => ("", "n"),
            Self::LastLetter => ("", "p"),
            Self::Open => ("Enter", "o"),
            Self::Back => ("Esc", "u"),
            Self::Choose => ("", "x"),
            Self::ChooseAll => ("Ctrl+A", ""),
            Self::Find => ("Ctrl+L", "/"),
            Self::FindHere => ("Ctrl+F", ""),
            Self::Palette => ("Ctrl+K", ""),
            Self::Agent => ("Ctrl+J", ""),
            Self::Sync => ("F5", ""),
            Self::NextTab => ("Ctrl+Tab", ""),
            Self::Sidebar => ("F9", ""),
            Self::Larger => ("Ctrl++", ""),
            Self::Smaller => ("Ctrl+-", ""),
            Self::UsualSize => ("Ctrl+0", ""),
            Self::Inbox => ("Ctrl+1", "g i"),
            Self::Starred => ("Ctrl+2", "g s"),
            Self::Snoozed => ("Ctrl+3", "g b"),
            Self::Sent => ("Ctrl+4", "g t"),
            Self::Drafts => ("Ctrl+5", "g d"),
            Self::Files => ("Ctrl+7", "g f"),
            Self::Archived => ("Ctrl+6", "g a"),
            Self::Settings => ("Ctrl+,", ""),
            Self::Keys => ("F1", "?"),
            Self::Quit => ("Ctrl+Q", ""),
            _ => ("", ""),
        }
    }

    /// The name and the keys, for a tip.
    pub fn tip(self, letters: bool) -> String {
        let (always, letter) = self.keys();
        let keys = if letters && !letter.is_empty() { letter } else { always };
        if keys.is_empty() { self.title().into() } else { format!("{}  ({keys})", self.title()) }
    }

    /// Those that work with anything in focus.
    pub fn from_key(key: &Key, m: Modifiers) -> Option<Self> {
        if let Key::Named(n) = key {
            return Some(match n {
                Named::F1 => Self::Keys,
                Named::F5 => Self::Sync,
                Named::F9 => Self::Sidebar,
                Named::Tab if m.control() => Self::NextTab,
                _ => return None,
            });
        }
        let Key::Character(c) = key else { return None };
        if !m.control() || m.alt() || m.logo() {
            return None;
        }
        Some(match (c.to_lowercase().as_str(), m.shift()) {
            ("n", false) => Self::Write,
            ("r", false) => Self::Reply,
            ("r", true) => Self::ReplyAll,
            ("f", true) => Self::Forward,
            ("e", false) => Self::Archive,
            ("d", false) => Self::Star,
            ("u", false) => Self::Unread,
            ("b", false) => Self::Snooze,
            ("v", true) => Self::MoveTo,
            ("p", false) => Self::Print,
            ("z", false) => Self::Undo,
            ("a", false) => Self::ChooseAll,
            ("l", false) => Self::Find,
            ("f", false) => Self::FindHere,
            ("k", false) => Self::Palette,
            ("j", false) => Self::Agent,
            // "=" is where "+" is on many keyboards
            ("+" | "=", _) => Self::Larger,
            ("-" | "_", _) => Self::Smaller,
            ("0", _) => Self::UsualSize,
            ("1", _) => Self::Inbox,
            ("2", _) => Self::Starred,
            ("3", _) => Self::Snoozed,
            ("4", _) => Self::Sent,
            ("5", _) => Self::Drafts,
            ("6", _) => Self::Archived,
            ("7", _) => Self::Files,
            (",", _) => Self::Settings,
            ("q", _) => Self::Quit,
            _ => return None,
        })
    }

    /// Something that is done to a conversation.
    pub fn is_for_mail(self) -> bool {
        matches!(
            self,
            Self::Archive
                | Self::Star
                | Self::Unread
                | Self::Snooze
                | Self::MoveTo
                | Self::ChooseAll
                | Self::Reply
                | Self::ReplyAll
                | Self::Forward
                | Self::Undo
                | Self::NextTab
        )
    }

    /// A single letter, as it is written; `g`: after a g.
    pub fn from_letter(text: &str, g: bool) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        let want = if g { format!("g {text}") } else { text.to_string() };
        Self::ALL.into_iter().find(|c| {
            let l = c.keys().1;
            l == want || (l.strip_prefix("Shift+") == Some(&want))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters() {
        assert_eq!(Cmd::from_letter("e", false), Some(Cmd::Archive));
        assert_eq!(Cmd::from_letter("U", false), Some(Cmd::Unread));
        assert_eq!(Cmd::from_letter("u", false), Some(Cmd::Back));
        assert_eq!(Cmd::from_letter("a", true), Some(Cmd::Archived));
        assert_eq!(Cmd::from_letter("", false).map(Cmd::title), None);
        // Each has its sign, whatever the theme has
        for c in Cmd::ALL {
            assert!(crate::icons::body(c.icon()).is_some(), "{c:?}");
        }
        // No two do the same
        for (i, a) in Cmd::ALL.iter().enumerate() {
            for b in &Cmd::ALL[i + 1..] {
                assert!(a.keys().0.is_empty() || a.keys().0 != b.keys().0, "{a:?} {b:?}");
                assert!(a.keys().1.is_empty() || a.keys().1 != b.keys().1, "{a:?} {b:?}");
            }
        }
    }
}
