//! What was written before, to go back to: the editor does not remember.

use std::time::{Duration, Instant};

use cosmic::iced::widget::text_editor::{Action, Edit};

/// The text, and where the cursor was: line and column.
pub type State = (String, (usize, usize));

/// So many steps are remembered, and so many bytes in all of them.
const MOST: usize = 300;
const LARGEST: usize = 8_000_000;
/// After a rest like this, what is written is a step of its own.
const REST: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    Letter,
    Space,
    Erase,
    /// All else: always a step of its own.
    Other,
}

impl Change {
    /// None when it changes nothing.
    pub fn of(a: &Action) -> Option<Self> {
        match a {
            Action::Edit(Edit::Insert(c)) if c.is_whitespace() => Some(Self::Space),
            Action::Edit(Edit::Insert(_)) => Some(Self::Letter),
            Action::Edit(Edit::Backspace | Edit::Delete) => Some(Self::Erase),
            Action::Edit(_) => Some(Self::Other),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct History {
    back: Vec<State>,
    forward: Vec<State>,
    last: Option<(Change, Instant)>,
}

impl History {
    /// Something is about to change. A word is one step, with the space
    /// after it.
    pub fn before(&mut self, kind: Change, now: impl FnOnce() -> State) {
        let same = self.last.is_some_and(|(k, t)| {
            t.elapsed() < REST && k != Change::Other && (k == kind || (k == Change::Letter && kind == Change::Space))
        });
        if !same {
            self.back.push(now());
            let mut size = 0;
            let kept = self.back.iter().rev().take(MOST).take_while(|s| {
                size += s.0.len();
                size < LARGEST
            });
            let gone = self.back.len() - kept.count().max(1);
            self.back.drain(..gone);
        }
        self.forward.clear();
        self.last = Some((kind, Instant::now()));
    }

    /// The cursor was moved: what comes is another step.
    pub fn moved(&mut self) {
        self.last = None;
    }

    pub fn undo(&mut self, now: State) -> Option<State> {
        self.last = None;
        let s = self.back.pop()?;
        self.forward.push(now);
        Some(s)
    }

    pub fn redo(&mut self, now: State) -> Option<State> {
        self.last = None;
        let s = self.forward.pop()?;
        self.back.push(now);
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(h: &mut History, text: &mut String, more: &str) {
        for c in more.chars() {
            let kind = if c == ' ' { Change::Space } else { Change::Letter };
            h.before(kind, || (text.clone(), (0, text.len())));
            text.push(c);
        }
    }

    fn undo(h: &mut History, text: &mut String) -> bool {
        h.undo((text.clone(), (0, text.len()))).map(|s| *text = s.0).is_some()
    }

    #[test]
    fn a_word_at_a_time() {
        let (mut h, mut t) = (History::default(), String::new());
        write(&mut h, &mut t, "ett två tre");
        assert!(undo(&mut h, &mut t));
        assert_eq!(t, "ett två ");
        assert!(undo(&mut h, &mut t));
        assert_eq!(t, "ett ");
        t = h.redo((t.clone(), (0, 0))).unwrap().0;
        assert_eq!(t, "ett två ");
        // Something new: what was taken back is gone
        write(&mut h, &mut t, "x");
        assert!(h.redo((t.clone(), (0, 0))).is_none());
        while undo(&mut h, &mut t) {}
        assert_eq!(t, "");
    }

    #[test]
    fn steps_of_their_own() {
        let (mut h, mut t) = (History::default(), "abc".to_string());
        for _ in 0..2 {
            h.before(Change::Other, || (t.clone(), (0, 0)));
            t.push('!');
        }
        assert!(undo(&mut h, &mut t));
        assert_eq!(t, "abc!");
        write(&mut h, &mut t, "d");
        h.moved();
        write(&mut h, &mut t, "e");
        assert!(undo(&mut h, &mut t));
        assert_eq!(t, "abc!d");
        // Never without the newest, however large it is
        let mut h = History::default();
        h.before(Change::Other, || ("x".repeat(LARGEST * 2), (0, 0)));
        assert!(h.undo((String::new(), (0, 0))).is_some());
        for i in 0..MOST * 2 {
            h.before(Change::Other, || (i.to_string(), (0, 0)));
        }
        assert_eq!(h.back.len(), MOST);
    }
}
