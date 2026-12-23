//! What is written looks as it will be read: bold is bold. And the words that
//! are spelled wrong are shown in another colour, and the one that is pressed
//! can be put right.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use cosmic::Element;
use cosmic::iced::advanced::text::Highlighter;
use cosmic::iced::advanced::text::highlighter::Format;
use cosmic::iced::advanced::widget::{Tree, Widget, tree};
use cosmic::iced::advanced::{Layout, Renderer as _, layout, mouse, renderer};
use cosmic::iced::alignment::Vertical;
use cosmic::iced::widget::text::Wrapping;
use cosmic::iced::widget::text_editor::{Cursor, Position};
use cosmic::iced::{Font, Length, Rectangle, Size, font};
use cosmic::widget::{container, row, text_editor};
use kuvert_core::compose::{self, shape};
use kuvert_core::spell::{self, Speller};
use kuvert_core::{sv, tr};

use crate::app::{App, Message, Task, Undo, blocking};
use crate::style::{Look, act, color, gap, small};
use crate::write::{WriteMessage, Writing, to_body};

#[derive(Debug, Clone)]
pub enum SpellMessage {
    Loaded(Option<Arc<Speller>>),
    /// What was meant with a word.
    Suggested(String, Vec<String>),
    Correct(String),
    /// The word is right.
    Learn,
}

fn say(m: SpellMessage) -> Message {
    Message::Write(WriteMessage::Spell(m))
}

/// The word that the cursor is in, when it is wrong.
pub struct Odd {
    line: usize,
    place: Range<usize>,
    word: String,
    /// None until they have been found.
    meant: Option<Vec<String>>,
}

#[derive(Default)]
pub struct Spelling {
    odd: Option<Odd>,
    /// Something was just written: the word is not done yet.
    typing: bool,
    /// Names of people, and what the user has said is right.
    also: Arc<HashSet<String>>,
}

#[derive(Clone)]
pub struct Rules {
    speller: Option<Arc<Speller>>,
    also: Arc<HashSet<String>>,
    /// A backslash is a sign too.
    escaped: bool,
    /// Where something is being written.
    not_at: Option<(usize, usize)>,
}

impl PartialEq for Rules {
    fn eq(&self, o: &Self) -> bool {
        self.speller.is_some() == o.speller.is_some()
            && Arc::ptr_eq(&self.also, &o.also)
            && self.escaped == o.escaped
            && self.not_at == o.not_at
    }
}

/// Finds them for the editor, one line at a time.
pub struct Marker {
    rules: Rules,
    line: usize,
}

impl Highlighter for Marker {
    type Settings = Rules;
    /// Of compose::shape.
    type Highlight = u8;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, u8)>;

    fn new(rules: &Rules) -> Self {
        Self { rules: rules.clone(), line: 0 }
    }

    fn update(&mut self, rules: &Rules) {
        self.rules = rules.clone();
        self.line = 0;
    }

    fn change_line(&mut self, line: usize) {
        self.line = self.line.min(line);
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        let n = self.line;
        self.line += 1;
        let mut shapes = compose::shapes(line, self.rules.escaped);
        let wrong = self.rules.speller.as_ref().map(|s| s.wrong(line, &self.rules.also)).unwrap_or_default();
        let here = self.rules.not_at.filter(|p| p.0 == n).map(|p| p.1);
        for w in wrong.into_iter().filter(|w| Some(w.end) != here) {
            shapes[w].iter_mut().for_each(|b| *b |= shape::WRONG);
        }
        let mut v = vec![];
        let mut at = 0;
        for run in shapes.chunk_by(|a, b| a == b) {
            if run[0] != 0 {
                v.push((at..at + run.len(), run[0]));
            }
            at += run.len();
        }
        v.into_iter()
    }

    fn current_line(&self) -> usize {
        self.line
    }
}

impl Writing {
    pub fn rules(&self, speller: Option<&Arc<Speller>>) -> Rules {
        let p = self.body.cursor().position;
        Rules {
            speller: speller.cloned(),
            also: self.spelling.also.clone(),
            escaped: self.draft.escaped,
            not_at: self.spelling.typing.then_some((p.line, p.column)),
        }
    }
}

impl App {
    /// The first time that something is written.
    pub fn load_speller(&self) -> Task {
        if self.speller.is_some() || !self.config.spelling {
            return Task::none();
        }
        blocking(|| Speller::load().map(Arc::new), |s| say(SpellMessage::Loaded(s)))
    }

    /// The names of those it goes to, and of those it is about, are right.
    pub fn learn_names(&mut self) {
        let Some(w) = &mut self.writing else { return };
        let mut also: HashSet<String> = self.config.words.iter().map(|w| w.to_lowercase()).collect();
        let d = &w.draft;
        let people = [d.to.as_str(), &d.cc, &d.bcc].into_iter().chain(self.accounts.iter().flat_map(|a| [a.name.as_str(), &a.signature]));
        for text in people.flat_map(str::lines) {
            also.extend(spell::words(text).into_iter().map(|r| text[r].to_lowercase()));
        }
        for text in d.quote.lines() {
            let names = spell::words(text).into_iter().map(|r| &text[r]).filter(|w| w.starts_with(char::is_uppercase));
            also.extend(names.map(str::to_lowercase));
        }
        if also != *w.spelling.also {
            w.spelling.also = Arc::new(also);
        }
    }

    /// The cursor is somewhere else, or something was written.
    pub fn look_at_word(&mut self, typing: bool) -> Task {
        let Some(w) = &mut self.writing else { return Task::none() };
        w.spelling.typing = typing;
        let before = w.spelling.odd.take();
        let Some(s) = self.speller.clone().filter(|_| self.config.spelling && !typing) else { return Task::none() };
        let c = w.body.cursor();
        if c.selection.is_some_and(|s| s != c.position) {
            return Task::none();
        }
        let Some(line) = w.body.line(c.position.line).map(|l| l.text.to_string()) else { return Task::none() };
        let wrong = s.wrong(&line, &w.spelling.also);
        let Some(place) = wrong.into_iter().find(|r| (r.start..=r.end).contains(&c.position.column)) else { return Task::none() };
        let word = line[place.clone()].to_string();
        let meant = before.filter(|o| o.word == word).and_then(|o| o.meant);
        let there = meant.is_some();
        w.spelling.odd = Some(Odd { line: c.position.line, place, word: word.clone(), meant });
        if there {
            return Task::none();
        }
        let text = w.body.text();
        blocking(
            move || {
                let v = s.suggest(&word, &text);
                (word, v)
            },
            |(word, v)| say(SpellMessage::Suggested(word, v)),
        )
    }

    pub fn spell_update(&mut self, m: SpellMessage) -> Task {
        match m {
            SpellMessage::Loaded(s) => self.speller = s,
            SpellMessage::Suggested(word, v) => {
                if let Some(o) = self.writing.as_mut().and_then(|w| w.spelling.odd.as_mut()).filter(|o| o.word == word) {
                    o.meant = Some(v);
                }
            }
            SpellMessage::Correct(right) => {
                let Some(w) = &mut self.writing else { return Task::none() };
                let Some(o) = w.spelling.odd.take() else { return Task::none() };
                // Only if it is still there
                if w.body.line(o.line).is_none_or(|l| l.text.get(o.place.clone()) != Some(o.word.as_str())) {
                    return Task::none();
                }
                let at = |column| Position { line: o.line, column };
                w.body.move_to(Cursor { position: at(o.place.end), selection: Some(at(o.place.start)) });
                w.paste(right);
                return Task::batch([self.changed(), to_body()]);
            }
            SpellMessage::Learn => {
                let Some(o) = self.writing.as_mut().and_then(|w| w.spelling.odd.take()) else { return Task::none() };
                let words = if sv() { format!("”{}” räknas som rätt", o.word) } else { format!("“{}” counts as right", o.word) };
                self.config.words.push(o.word.clone());
                self.learn_names();
                let saved = self.save_config();
                return Task::batch([saved, self.toast(words, Some(Undo::Learn(o.word)), 6), to_body()]);
            }
        }
        Task::none()
    }

    pub fn unlearn(&mut self, word: &str) -> Task {
        self.config.words.retain(|w| w != word);
        self.learn_names();
        self.save_config()
    }
}

/// What can be done about the word that the cursor is in.
pub fn strip(look: Look, w: &Writing) -> Element<'_, Message> {
    let Some(o) = &w.spelling.odd else { return gap(0.0, 0.0) };
    let words: Element<'_, Message> = match &o.meant {
        None => small(tr("Söker förslag …", "Looking for suggestions …")).class(color(look.dim)).into(),
        Some(v) if v.is_empty() => {
            let s = if sv() { format!("Inga förslag för ”{}”", o.word) } else { format!("No suggestions for “{}”", o.word) };
            small(s).wrapping(Wrapping::None).class(color(look.dim)).into()
        }
        // As many as there is room for
        Some(v) => cosmic::iced::widget::responsive(move |size| {
            let mut left = size.width;
            let mut r = row::with_capacity(v.len()).spacing(6);
            for (i, s) in v.iter().enumerate() {
                left -= s.chars().count() as f32 * 9.2 + 32.0;
                if i > 0 && left < 0.0 {
                    break;
                }
                r = r.push(act(look, None, s.clone(), false, Some(say(SpellMessage::Correct(s.clone())))));
            }
            r.into()
        })
        .into(),
    };
    let right = act(look, Some("list-add-symbolic"), tr("Det är rätt", "It is right"), false, Some(say(SpellMessage::Learn)));
    let words = container(words).width(Length::Fill).height(Length::Fill).align_y(Vertical::Center).clip(true);
    let r = row::with_capacity(2).push(words).push(right).spacing(6).align_y(Vertical::Center);
    container(r).padding([0, 18]).height(36).into()
}

fn format(s: u8) -> Format<Font> {
    let look = Look::now();
    let color = match s {
        _ if s & shape::SIGN != 0 => Some(look.faint),
        _ if s & shape::WRONG != 0 => Some(look.danger),
        _ if s & shape::LINK != 0 => Some(look.accent_text),
        _ => None,
    };
    let mut f = cosmic::font::default();
    if s & shape::BOLD != 0 {
        f.weight = font::Weight::Semibold;
    }
    if s & shape::ITALIC != 0 {
        f.style = font::Style::Italic;
    }
    Format { color, font: Some(f) }
}

/// Marks the wrong words in what an editor shows. The editor of libcosmic has
/// the menu that is wanted, but takes no highlighter; the one below it does.
/// So this is that one, with the same content and size: it colours the words
/// and draws nothing itself.
struct Marks<'a>(Element<'a, Message>);

pub fn marked<'a>(
    content: &'a text_editor::Content<cosmic::Renderer>,
    rules: Rules,
    size: f32,
    padding: u16,
    editor: Element<'a, Message>,
) -> Element<'a, Message> {
    let below = cosmic::iced::widget::text_editor(content)
        .size(size)
        .height(Length::Fill)
        .padding(padding)
        .highlight_with::<Marker>(rules, |shape, _| format(*shape));
    cosmic::iced::widget::stack![Element::new(Marks(below.into())), editor].into()
}

impl Widget<Message, cosmic::Theme, cosmic::Renderer> for Marks<'_> {
    fn tag(&self) -> tree::Tag {
        self.0.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.0.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.0.as_widget().children()
    }

    fn diff(&mut self, tree: &mut Tree) {
        self.0.as_widget_mut().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.0.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &cosmic::Renderer, limits: &layout::Limits) -> layout::Node {
        self.0.as_widget_mut().layout(tree, renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut cosmic::Renderer,
        theme: &cosmic::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        // The words get their colours when they are drawn: this is outside
        // of what can be seen
        let nowhere = Rectangle { x: layout.bounds().x, y: layout.bounds().y, width: 0.0, height: 0.0 };
        renderer.with_layer(nowhere, |r| self.0.as_widget().draw(tree, r, theme, style, layout, cursor, viewport));
    }
}
