//! From the HTML or plain text of a message to a few simple kinds of blocks,
//! which the program draws itself. There is no browser in Kuvert: scripts,
//! forms, styles and frames have nothing to run in, and nothing is fetched
//! from the network unless the user asks for the pictures.

mod letter;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use html5ever::driver::ParseOpts;
use html5ever::parse_document;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use regex::Regex;

use crate::address::is_trick;
use crate::links;

/// More than this is not laid out: nobody reads it, and it takes time.
const MAX_INPUT: usize = 3_000_000;
const MAX_BLOCKS: usize = 6_000;
const MAX_DEPTH: usize = 180;
const MAX_QUOTE: u8 = 8;
const MAX_COLUMNS: usize = 20;
/// Letters on a line in the narrowest window that a table should look well in.
const SURE_ROOM: u16 = 56;
const MAX_TRACKERS: usize = 200;
/// Of words, however the blocks add up.
const MAX_WORDS: usize = 3_000_000;
/// Tags within tags within tags take longer and longer to make sense of. A
/// message made to be slow is only read this far.
const MAX_TIME: Duration = Duration::from_millis(700);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Text,
    /// 1 to 3, the largest first.
    Heading(u8),
    /// "•" or "3.", and how deep.
    Item(String, u8),
    /// As it is written: code and tables of letters.
    Pre,
    /// Of a table with words and figures.
    Row(Row),
    /// A link that the sender has made to look like a button.
    Button,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// How the columns share what room there is, the same for all of the
    /// table. None in a column that is empty.
    pub widths: Arc<[u16]>,
    /// How many letters wide it is when no cell has to break its lines.
    pub letters: u16,
}

/// The words between the cells are not in any of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub spans: Range<usize>,
    pub columns: Range<usize>,
    pub right: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// In the message itself.
    Cid(String),
    Data(Vec<u8>),
    /// On the network: shown only when the user says so.
    Remote(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text { spans: Vec<Span>, kind: Kind, quote: u8 },
    Image { source: Source, alt: String, link: Option<String>, width: Option<f32> },
    Rule,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub blocks: Vec<Block>,
    /// From here on it is only what was answered.
    pub quoted: Option<usize>,
    /// Pictures that nobody sees, there to tell when the message is opened.
    pub trackers: Vec<String>,
    /// It was too much, and the end is missing.
    pub cut: bool,
}

impl Page {
    pub fn remote(&self) -> Vec<String> {
        let mut v: Vec<String> = vec![];
        for b in &self.blocks {
            if let Block::Image { source: Source::Remote(u), .. } = b
                && !v.contains(u)
            {
                v.push(u.clone());
            }
        }
        v
    }

    /// The words, as they are seen. `links`: with the name of the place that
    /// each leads to, but never the whole address, which may be a key.
    pub fn words(&self, links: bool, quoted: bool) -> String {
        let end = if quoted { self.blocks.len() } else { self.quoted.unwrap_or(self.blocks.len()) };
        Self::words_of(&self.blocks[..end], links)
    }

    /// The words as they are written here, for one that is to be written on:
    /// with the links, and with `marks` also what is bold or leaning. With
    /// `escape` nothing in the words is taken for marks.
    pub fn markdown(&self, marks: bool, escape: bool) -> String {
        let mut page = self.clone();
        for b in &mut page.blocks {
            let Block::Text { spans, kind, .. } = b else { continue };
            for s in spans.iter_mut() {
                let mark = |t: &str, m: &str| {
                    // The marks stand close to the words, or they are none
                    let words = t.trim();
                    if words.is_empty() { t.to_string() } else { t.replacen(words, &format!("{m}{words}{m}"), 1) }
                };
                if escape {
                    s.text = plain_marks(&s.text);
                }
                if let Some(l) = s.link.as_deref().filter(|l| links::allowed(l).is_some()) {
                    let words = s.text.trim();
                    let bare = l.trim_start_matches("mailto:").trim_end_matches('/');
                    if !words.is_empty() && words.trim_end_matches('/') != bare {
                        let shown = if escape { words.to_string() } else { words.replace(['[', ']'], "") };
                        let link = format!("[{shown}]({})", l.replace('(', "%28").replace(')', "%29"));
                        s.text = s.text.replacen(words, &link, 1);
                    }
                }
                if !marks {
                    continue;
                }
                if s.italic {
                    s.text = mark(&s.text, "*");
                }
                if s.bold {
                    s.text = mark(&s.text, "**");
                }
                if s.strike {
                    s.text = mark(&s.text, "~~");
                }
            }
            if let (Kind::Heading(n), Some(s)) = (&kind, spans.first_mut()) {
                s.text = format!("{} {}", "#".repeat(usize::from(*n)), s.text.trim_start());
            }
            if let Kind::Item(m, _) = kind
                && !m.ends_with('.')
            {
                *m = "-".into();
            }
        }
        page.words(false, true)
    }

    /// For the agent: what the program folds away is told apart, so that
    /// nothing is said there that the user does not know of.
    pub fn words_for_agent(&self, quoted: bool) -> String {
        let s = self.words(true, false);
        match self.quoted.filter(|_| quoted) {
            Some(q) => {
                format!("{s}\n\n[quoted from before, and folded away on the user's screen:]\n{}", Self::words_of(&self.blocks[q..], true))
            }
            None => s,
        }
    }

    fn words_of(blocks: &[Block], links: bool) -> String {
        let mut out = String::new();
        let mut in_list = false;
        for b in blocks {
            if out.len() > MAX_WORDS {
                break;
            }
            let Block::Text { spans, kind, quote } = b else { continue };
            if std::mem::replace(&mut in_list, matches!(kind, Kind::Item(..))) && !in_list {
                // Or it would be a part of the last thing in the list
                out.push('\n');
            }
            let mut line = String::new();
            for (i, s) in spans.iter().enumerate() {
                line.push_str(&s.text);
                let ends = spans.get(i + 1).is_none_or(|n| n.link != s.link);
                if links
                    && ends
                    && let Some(place) = leads_to(s)
                {
                    line.push_str(&format!(" [{} {place}]", crate::tr("länk:", "link:")));
                }
            }
            if matches!(kind, Kind::Row(_)) {
                line = line.replace('\n', " ");
            }
            let mark = "> ".repeat(usize::from((*quote).min(MAX_QUOTE)));
            if let Kind::Item(m, depth) = kind {
                line = format!("{}{m} {line}", "  ".repeat(usize::from(*depth)));
            }
            for l in line.lines() {
                out.push_str(&mark);
                out.push_str(l.trim_end());
                out.push('\n');
            }
            if !matches!(kind, Kind::Item(..)) {
                out.push('\n');
            }
        }
        out.trim().to_string()
    }

    /// The links with their words.
    pub fn links(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = vec![];
        for b in &self.blocks {
            match b {
                Block::Text { spans, .. } => {
                    let mut last: Option<&str> = None;
                    for s in spans {
                        if let Some(l) = &s.link {
                            match v.last_mut().filter(|_| last == Some(l)) {
                                Some((_, words)) => words.push_str(&s.text),
                                None => v.push((l.clone(), s.text.clone())),
                            }
                        }
                        last = s.link.as_deref();
                    }
                }
                Block::Image { link: Some(l), alt, .. } => v.push((l.clone(), alt.clone())),
                _ => {}
            }
        }
        v
    }
}

// ── Plain text ──────────────────────────────────────────────────────────

static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(?:https?://|www\.)[^\s<>"'`{}|\\^]{1,2000}|\b[a-z0-9._%+-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)+\b"#).expect("a rule")
});

/// "Den 1 maj 2026 skrev Anna:" before what is answered.
static WROTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)^\s*(?:(?:den|on|am|le|el|il)\s.{4,200}?(?:skrev|wrote|schrieb|a écrit|escribió)\b.{0,200}:?\s*|.{1,200}\b(?:skrev|wrote)\s.{0,80}:\s*|-{2,}\s*(?:ursprungligt meddelande|original message|vidarebefordrat meddelande|forwarded message).*)$")
        .expect("a rule")
});
/// Where in this the line, or the lines, begin that tell who wrote what comes
/// after it. What stands before is something else.
pub(crate) fn who_wrote(text: &str) -> Option<usize> {
    let end = text.trim_end().len();
    let starts = text[..end].rmatch_indices('\n').map(|(i, _)| i + 1).chain([0]).take(4);
    // Somebody or some day is named in it, and it is not a sentence
    let names = |s: &str| {
        let told = s.ends_with(':') && s.contains(|c: char| c.is_ascii_digit() || c == '@');
        s.trim_start().starts_with("--") || told && !s.lines().any(|l| l.trim_end().ends_with(['.', '!', '?']))
    };
    starts.into_iter().find(|i| WROTE.is_match(&text[*i..end]) && names(&text[*i..end]))
}

static FROM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:från|from|von|de)\s?:\s*\S").expect("a rule"));
static SENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|\n)\s*(?:skickat|sent|datum|date|gesendet)\s?:").expect("a rule"));

/// Text with its addresses made into links.
fn linked(text: &str, like: &Span) -> Vec<Span> {
    let mut v = vec![];
    let mut at = 0;
    for m in LINK.find_iter(text) {
        // A full stop after a link is the end of the sentence
        let mut s = m.as_str().trim_end_matches(['.', ',', ':', ';', '!', '?', '*', '_']);
        let (open, mut close) = (s.matches(['(', '[']).count(), s.matches([')', ']']).count());
        while s.ends_with([')', ']']) && open < close {
            s = &s[..s.len() - 1];
            close -= 1;
        }
        let href = if s.contains("://") {
            s.to_string()
        } else if s.contains('@') && !s.contains('/') {
            format!("mailto:{s}")
        } else {
            format!("https://{s}")
        };
        if links::allowed(&href).is_none() {
            continue;
        }
        if m.start() > at {
            v.push(Span { text: text[at..m.start()].into(), ..like.clone() });
        }
        v.push(Span { text: s.into(), link: Some(href), ..like.clone() });
        at = m.start() + s.len();
    }
    if at < text.len() {
        v.push(Span { text: text[at..].into(), ..like.clone() });
    }
    v
}

fn visible(s: &str) -> String {
    s.chars().filter(|c| !is_trick(*c) && (!c.is_control() || matches!(c, '\n' | '\t'))).collect()
}

/// The words of a link at one of its pieces: "www.swed" and "bank.se" may
/// look different, but are read as one.
pub fn link_words(spans: &[Span], at: usize) -> String {
    let same = |s: &&Span| s.link == spans[at].link;
    let start = at - spans[..at].iter().rev().take_while(same).count();
    spans[start..].iter().take_while(same).map(|s| s.text.as_str()).collect()
}

/// With a backslash before all that would mean something in markdown.
fn plain_marks(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for (i, l) in s.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let words = l.trim_start();
        let digits = words.len() - words.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let first = l.len() - words.len() + digits;
        for (n, c) in l.char_indices() {
            let starts = n == first && if digits > 0 { matches!(c, '.' | ')') } else { matches!(c, '#' | '>' | '-' | '+' | '=') };
            if starts || matches!(c, '\\' | '*' | '_' | '~' | '`' | '[' | ']' | '<' | '&') {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

pub fn from_text(text: &str) -> Page {
    let whole = text.len();
    let text = &text[..text.floor_char_boundary(MAX_INPUT)];
    let mut p = Page { cut: text.len() < whole, ..Page::default() };
    let text = visible(&text.replace("\r\n", "\n").replace('\r', "\n"));
    let mut part: Vec<&str> = vec![];
    let mut depth = 0_u8;
    let mut flush = |part: &mut Vec<&str>, depth: u8| {
        let s = part.join("\n");
        part.clear();
        if s.trim().is_empty() || p.blocks.len() >= MAX_BLOCKS {
            return;
        }
        // Columns of letters only make sense when they are equally wide
        let table = s.lines().filter(|l| l.trim().contains("   ") || l.contains('\t')).count() > 1;
        let kind = if table { Kind::Pre } else { Kind::Text };
        p.blocks.push(Block::Text { spans: linked(s.trim_matches('\n'), &Span::default()), kind, quote: depth });
    };
    for l in text.lines() {
        let mut rest = l;
        let mut d = 0_u8;
        while let Some(r) = rest.strip_prefix('>') {
            d = d.saturating_add(1).min(MAX_QUOTE);
            rest = r.strip_prefix(' ').unwrap_or(r);
        }
        if d != depth || rest.trim().is_empty() {
            flush(&mut part, depth);
            depth = d;
        }
        if !rest.trim().is_empty() {
            part.push(rest);
        }
    }
    flush(&mut part, depth);
    p.quoted = quoted_from(&p.blocks);
    p
}

fn plain(b: &Block) -> String {
    match b {
        Block::Text { spans, .. } => spans.iter().map(|s| s.text.as_str()).collect(),
        _ => String::new(),
    }
}

/// Where what is answered begins: everything after is quoted, or one of the
/// lines that programs put before it.
fn quoted_from(blocks: &[Block]) -> Option<usize> {
    let is_quote = |b: &Block| matches!(b, Block::Text { quote, .. } if *quote > 0);
    let mut from = blocks.len();
    while from > 0 && (is_quote(&blocks[from - 1]) || (from < blocks.len() && !matches!(blocks[from - 1], Block::Text { .. }))) {
        from -= 1;
    }
    let from = (from < blocks.len()).then_some(from);
    let head = (0..blocks.len()).find(|i| {
        let s = plain(&blocks[*i]);
        if s.is_empty() || s.len() > 700 {
            return false;
        }
        let next = || blocks.iter().skip(*i).take(5).map(plain).collect::<Vec<_>>().join("\n");
        (WROTE.is_match(&s) && blocks.get(i + 1).is_some_and(|b| is_quote(b) || s.contains("---")))
            || (FROM.is_match(&s) && SENT.is_match(&next()))
    });
    let start = match (from, head) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => a.or(b)?,
    };
    // A message that is nothing but a quote is shown as it is
    blocks[..start].iter().any(|b| !plain(b).trim().is_empty()).then_some(start)
}

// ── HTML ────────────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct Style {
    span: Span,
    quote: u8,
    /// How many lists it is within.
    lists: u8,
    heading: u8,
    pre: bool,
    /// The lines are as they are written, though it is not `pre`.
    lines: bool,
    faint: Faint,
}

struct Layout {
    page: Page,
    spans: Vec<Span>,
    marker: Option<String>,
    hidden: HashSet<String>,
    /// What a <style> says of ".class", "#id" and "tag".
    faint: HashMap<String, Faint>,
    /// Quotes of the known mail programs, by the block they begin at.
    known: Option<usize>,
    /// The tables that this is within, with the blocks that are their rows.
    tables: Vec<Vec<usize>>,
    /// Rows that are made without a table, after each other.
    loose: Vec<usize>,
    /// Within a cell of a row, where all that comes is lines in it.
    in_cell: bool,
    /// How often what was written has been put away.
    flushes: usize,
}

pub fn from_html(html: &str) -> Page {
    from_html_until(html, Instant::now() + MAX_TIME)
}

/// The time is shared by all the parts of a message.
pub fn from_html_until(html: &str, end: Instant) -> Page {
    let mut parser = parse_document(RcDom::default(), ParseOpts::default());
    let (mut at, max) = (0, html.floor_char_boundary(MAX_INPUT));
    while at < max && Instant::now() < end {
        let next = html.floor_char_boundary((at + 4096).min(max));
        parser.process(html[at..next].into());
        at = next;
    }
    let dom = parser.finish();
    let mut l = Layout {
        page: Page { cut: at < html.len(), ..Page::default() },
        spans: vec![],
        marker: None,
        hidden: HashSet::new(),
        faint: HashMap::new(),
        known: None,
        tables: vec![],
        loose: vec![],
        in_cell: false,
        flushes: 0,
    };
    l.styles(&dom.document, 0);
    l.walk(&dom.document, &Style::default(), 0);
    l.flush(&Style::default());
    while matches!(l.page.blocks.last(), Some(Block::Rule)) {
        l.page.blocks.pop();
    }
    l.page.cut |= l.page.blocks.len() >= MAX_BLOCKS;
    let before = |i: &usize| l.page.blocks[..*i].iter().any(|b| !plain(b).trim().is_empty());
    l.page.quoted = match (l.known.filter(before), quoted_from(&l.page.blocks)) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
    .filter(|i| *i < l.page.blocks.len());
    l.page
}

fn attr(h: &Handle, name: &str) -> Option<String> {
    let NodeData::Element { attrs, .. } = &h.data else { return None };
    attrs.borrow().iter().find(|a| &*a.name.local == name).map(|a| a.value.to_string())
}

fn css<'a>(style: &'a str, name: &str) -> Option<&'a str> {
    style.split(';').rev().find_map(|d| {
        let (k, v) = d.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim().trim_end_matches("!important").trim())
    })
}

fn number(v: &str) -> Option<f32> {
    let v = v.trim();
    let end = v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len());
    let unit = v[end..].trim();
    let n: f32 = v[..end].parse().ok()?;
    // Nothing is nothing, whatever it is measured in
    (matches!(unit, "" | "px" | "pt") || n == 0.0).then_some(n)
}

/// What the sender has hidden is not shown, nor sent to the agent: such text
/// is meant for machines.
fn hides(style: &str) -> bool {
    let style = style.to_lowercase();
    let is = |k: &str, v: &str| css(&style, k) == Some(v);
    let tiny = |k: &str, below: f32| css(&style, k).and_then(number).is_some_and(|n| n <= below);
    let away = |k: &str| css(&style, k).and_then(|v| v.strip_prefix('-')).and_then(number).is_some_and(|n| n >= 500.0);
    is("display", "none")
        || away("text-indent")
        || (matches!(css(&style, "position"), Some("absolute" | "fixed")) && (away("left") || away("top")))
        || matches!(css(&style, "visibility"), Some("hidden" | "collapse"))
        || tiny("opacity", 0.05)
        || (tiny("max-height", 1.0) && css(&style, "overflow") == Some("hidden"))
        || (tiny("height", 0.0) && css(&style, "overflow") == Some("hidden"))
}

/// Whether the letters are too small to be seen, or have no colour, if it says
/// anything of that. What is within goes by it until it says something else:
/// many letters have a box without size around all that is to be read.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Faint {
    small: Option<bool>,
    clear: Option<bool>,
}

impl Faint {
    fn of(style: &str) -> Self {
        let style = style.to_lowercase();
        // The size is the first in it that is one: "bold 14px/1.5 Arial"
        let short = css(&style, "font").and_then(|f| {
            let mut all = f.split_whitespace().map(|w| w.split('/').next().unwrap_or(w));
            all.find(|w| *w == "0" || w.starts_with(|c: char| c.is_ascii_digit() || c == '.') && w.ends_with(|c: char| !c.is_ascii_digit()))
        });
        Self {
            small: css(&style, "font-size").or(short).and_then(is_small),
            clear: css(&style, "color").filter(|c| !matches!(*c, "inherit" | "unset" | "currentcolor")).map(is_clear),
        }
    }

    fn or(self, other: Self) -> Self {
        Self { small: self.small.or(other.small), clear: self.clear.or(other.clear) }
    }
}

/// A colour that nothing is seen of: "transparent", "#0000", "rgb(0 0 0 / 0%)".
fn is_clear(color: &str) -> bool {
    if let Some(hex) = color.strip_prefix('#') {
        return hex.is_ascii() && (hex.len() == 4 && hex.ends_with('0') || hex.len() == 8 && hex.ends_with("00"));
    }
    let Some((name, parts)) = color.split_once('(') else { return color == "transparent" };
    let parts = parts.trim_end_matches(')');
    let share = match parts.split_once('/') {
        Some((_, s)) => Some(s.trim()),
        None if name.starts_with("rgb") || name.starts_with("hsl") => parts.split([',', ' ']).filter(|p| !p.is_empty()).nth(3),
        None => None,
    };
    share.is_some_and(|s| match s.strip_suffix('%') {
        Some(n) => n.parse::<f32>().is_ok_and(|n| n <= 5.0),
        None => s.parse::<f32>().is_ok_and(|n| n <= 0.05),
    })
}

/// None if it goes by what it is within.
fn is_small(size: &str) -> Option<bool> {
    let end = size.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(size.len());
    let Ok(n) = size[..end].parse::<f32>() else {
        return matches!(size, "xx-small" | "x-small" | "small" | "medium" | "large" | "x-large" | "xx-large" | "initial").then_some(false);
    };
    match size[end..].trim() {
        "em" => (n <= 0.1).then_some(true),
        "%" => (n <= 10.0).then_some(true),
        "rem" => Some(n <= 0.1),
        "" | "px" | "pt" => Some(n <= 2.0),
        // Parts of the window, centimetres and so on
        _ => Some(n == 0.0),
    }
}

impl Layout {
    /// Classes that a <style> hides everywhere, not only on small screens.
    fn styles(&mut self, h: &Handle, depth: usize) {
        static RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([^{}]+)\{([^{}]*)\}").expect("a rule"));
        if depth > MAX_DEPTH {
            return;
        }
        if let NodeData::Element { name, .. } = &h.data
            && &*name.local == "style"
        {
            let mut sheet = String::new();
            for c in h.children.borrow().iter() {
                if let NodeData::Text { contents } = &c.data {
                    sheet.push_str(&contents.borrow());
                }
            }
            for r in RULE.captures_iter(&without_at_rules(&sheet)) {
                let faint = Faint::of(&r[2]);
                if faint != Faint::default() && self.faint.len() < 5_000 {
                    for s in r[1].split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.contains([' ', ':', '>', '[', '+', '~'])) {
                        let place = if s.contains('.') { s.find('.').unwrap_or(0) } else { 0 };
                        let old = self.faint.get(&s[place..]).copied().unwrap_or_default();
                        self.faint.insert(s[place..].into(), faint.or(old));
                    }
                }
                if hides(&r[2]) {
                    for s in r[1].split(',').map(str::trim).filter(|s| !s.contains([' ', ':', '>', '[', '+', '~'])) {
                        // .a, p.a and #a, but not .a.b, which is only some of them
                        if let Some((_, c)) = s.split_once('.').filter(|(_, c)| !c.contains(['.', '#'])) {
                            self.hidden.insert(c.to_lowercase());
                        } else if let Some(i) = s.strip_prefix('#').filter(|i| !i.contains(['.', '#'])) {
                            self.hidden.insert(format!("#{}", i.to_lowercase()));
                        }
                    }
                }
            }
            return;
        }
        for c in h.children.borrow().iter() {
            self.styles(c, depth + 1);
        }
    }

    /// Whether the sender has seen to it that nobody sees it.
    fn unseen(&self, h: &Handle) -> bool {
        hides(&attr(h, "style").unwrap_or_default())
            || attr(h, "hidden").is_some()
            || attr(h, "class").is_some_and(|c| c.to_lowercase().split_whitespace().any(|c| self.hidden.contains(c)))
            || attr(h, "id").is_some_and(|i| self.hidden.contains(&format!("#{}", i.to_lowercase())))
    }

    fn faint(&self, name: &str, style: &str, class: &str, id: &str) -> Faint {
        let said = |s: String| self.faint.get(&s).copied().unwrap_or_default();
        let mut f = Faint::of(style);
        if !self.faint.is_empty() {
            f = f.or(said(format!("#{id}")));
            f = class.split_whitespace().fold(f, |f, c| f.or(said(format!(".{c}")))).or(said(name.into()));
        }
        f
    }

    fn flush(&mut self, st: &Style) {
        if self.in_cell {
            return self.new_line();
        }
        self.flushes += 1;
        let mut spans = std::mem::take(&mut self.spans);
        if !st.pre {
            // Spaces at the ends of the lines are not seen
            if let Some(f) = spans.first_mut() {
                f.text = f.text.trim_start().into();
            }
            if let Some(l) = spans.last_mut() {
                l.text = l.text.trim_end().into();
            }
        }
        spans.retain(|s| !s.text.is_empty());
        if spans.iter().all(|s| s.text.trim().is_empty()) || self.page.blocks.len() >= MAX_BLOCKS {
            return;
        }
        let kind = match self.marker.take() {
            Some(m) => Kind::Item(m, st.lists.saturating_sub(1).min(5)),
            None if st.pre => Kind::Pre,
            None if st.heading > 0 => Kind::Heading(st.heading),
            None => Kind::Text,
        };
        self.page.blocks.push(Block::Text { spans: told_apart(spans), kind, quote: st.quote });
    }

    fn write(&mut self, text: &str, st: &Style) {
        if st.faint.small == Some(true) || st.faint.clear == Some(true) {
            return;
        }
        if st.lines && !st.pre && text.contains('\n') {
            let st = Style { lines: false, ..st.clone() };
            for (i, line) in text.split('\n').enumerate() {
                if i > 0 {
                    self.line_ends(&st);
                }
                self.write(line, &st);
            }
            return;
        }
        let text = visible(text);
        let mut s = String::with_capacity(text.len());
        if st.pre {
            s = text;
        } else {
            let mut space = self.spans.last().is_none_or(|l| l.text.ends_with([' ', '\n']));
            for c in text.chars() {
                // Zero width joiners between spaces only push the preview out
                if c.is_whitespace() || (matches!(c, '\u{200C}' | '\u{200D}' | '\u{2007}' | '\u{FFFC}') && space) {
                    if !space {
                        s.push(' ');
                    }
                    space = true;
                } else {
                    s.push(c);
                    space = false;
                }
            }
        }
        if s.is_empty() {
            return;
        }
        let new = if st.span.link.is_none() { linked(&s, &st.span) } else { vec![Span { text: s, ..st.span.clone() }] };
        for n in new {
            match self.spans.last_mut() {
                Some(l) if l.bold == n.bold && l.italic == n.italic && l.strike == n.strike && l.code == n.code && l.link == n.link => {
                    l.text.push_str(&n.text);
                }
                _ => self.spans.push(n),
            }
        }
    }

    fn line_ends(&mut self, st: &Style) {
        if self.spans.is_empty() {
            return;
        }
        if self.in_cell {
            return self.new_line();
        }
        // Two in a row begin a new paragraph
        if self.spans.last().is_some_and(|s| s.text.ends_with('\n')) && !st.pre {
            self.flush(st);
        } else {
            let s = Span { text: "\n".into(), link: None, ..st.span.clone() };
            self.spans.push(s);
        }
    }

    fn children(&mut self, h: &Handle, st: &Style, depth: usize) {
        for c in h.children.borrow().iter() {
            self.walk(c, st, depth + 1);
        }
    }

    /// On lines of its own.
    fn block(&mut self, h: &Handle, before: &Style, st: &Style, depth: usize) {
        self.flush(before);
        self.children(h, st, depth);
        self.flush(st);
    }

    /// What the letters in it look like.
    fn within(&self, h: &Handle, st: &Style) -> Style {
        let mut new = st.clone();
        let NodeData::Element { name, .. } = &h.data else { return new };
        let low = |k: &str| attr(h, k).unwrap_or_default().to_lowercase();
        let style = attr(h, "style").unwrap_or_default();
        new.faint = self.faint(&name.local, &style, &low("class"), &low("id")).or(st.faint);
        if &*name.local == "font" && attr(h, "size").is_some() {
            new.faint.small = Some(false);
        }
        match css(&style, "font-weight").map(str::to_lowercase).as_deref() {
            Some("bold" | "bolder" | "600" | "700" | "800" | "900") => new.span.bold = true,
            Some("normal" | "400" | "300") => new.span.bold = false,
            _ => {}
        }
        if let Some(w) = css(&style, "white-space").map(str::to_lowercase) {
            new.lines = matches!(w.as_str(), "pre" | "pre-wrap" | "pre-line" | "break-spaces");
        }
        if css(&style, "font-style").is_some_and(|v| v.eq_ignore_ascii_case("italic")) {
            new.span.italic = true;
        }
        new
    }

    fn walk(&mut self, h: &Handle, st: &Style, depth: usize) {
        if depth > MAX_DEPTH || self.page.blocks.len() >= MAX_BLOCKS {
            return;
        }
        let name = match &h.data {
            NodeData::Text { contents } => return self.write(&contents.borrow(), st),
            NodeData::Document => return self.children(h, st, depth),
            NodeData::Element { name, .. } => name.local.to_string(),
            _ => return,
        };
        let style = attr(h, "style").unwrap_or_default();
        let class = attr(h, "class").unwrap_or_default().to_lowercase();
        let id = attr(h, "id").unwrap_or_default().to_lowercase();
        let hidden = self.unseen(h);
        if name == "img" {
            return self.picture(h, st, &style, hidden);
        }
        if hidden {
            return;
        }
        let mut new = self.within(h, st);
        if class.contains("gmail_quote")
            || id == "appendonsend"
            || id == "divrplyfwdmsg"
            || class.contains("moz-cite-prefix")
            || class.contains("yahoo_quoted")
        {
            self.flush(st);
            self.known.get_or_insert(self.page.blocks.len());
        }
        match name.as_str() {
            n if NOT_SEEN.contains(&n) => {}
            "br" => self.line_ends(st),
            "hr" => {
                self.flush(st);
                if !matches!(self.page.blocks.last(), None | Some(Block::Rule)) {
                    self.page.blocks.push(Block::Rule);
                }
            }
            "b" | "strong" => {
                new.span.bold = true;
                self.children(h, &new, depth);
            }
            "i" | "em" | "cite" | "address" => {
                new.span.italic = true;
                self.children(h, &new, depth);
            }
            "s" | "strike" | "del" => {
                new.span.strike = true;
                self.children(h, &new, depth);
            }
            "code" | "tt" | "kbd" | "samp" => {
                new.span.code = true;
                self.children(h, &new, depth);
            }
            "a" => {
                if let Some(u) = attr(h, "href").as_deref().and_then(links::allowed) {
                    new.span.link = Some(u.into());
                }
                let is_block = css(&style, "display").is_some_and(|d| d.eq_ignore_ascii_case("block"));
                if is_block || painted(h) {
                    self.flush(st);
                    let from = self.page.blocks.len();
                    self.block(h, st, &new, depth);
                    self.button(h, from);
                } else {
                    self.children(h, &new, depth);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                new.heading = name.as_bytes()[1].saturating_sub(b'0').min(3);
                new.span.bold = false;
                self.block(h, st, &new, depth);
            }
            "blockquote" => {
                // Used by some only to move text to the right
                if attr(h, "type").is_some_and(|t| t.eq_ignore_ascii_case("cite")) || !style.contains("margin") || class.contains("quote") {
                    new.quote = new.quote.saturating_add(1).min(MAX_QUOTE);
                }
                self.block(h, st, &new, depth);
            }
            "pre" | "listing" | "xmp" => {
                new.pre = true;
                self.block(h, st, &new, depth);
            }
            "ul" | "ol" | "menu" | "dir" => {
                self.flush(st);
                new.lists = new.lists.saturating_add(1);
                let mut n = attr(h, "start").and_then(|s| s.parse().ok()).unwrap_or(1_u32);
                for c in h.children.borrow().iter() {
                    let item = matches!(&c.data, NodeData::Element { name, .. } if &*name.local == "li");
                    if item {
                        self.marker = Some(if name == "ol" { format!("{n}.") } else { "•".into() });
                        n = n.saturating_add(1);
                    }
                    self.walk(c, &new, depth + 1);
                    if item {
                        self.flush(&new);
                        self.marker = None;
                    }
                }
            }
            "li" => {
                let had = self.marker.take();
                self.flush(st);
                self.marker = had;
                if new.lists == 0 {
                    new.lists = 1;
                    self.marker.get_or_insert("•".into());
                }
                self.children(h, &new, depth);
                self.flush(&new);
            }
            "tr" => self.table_row(h, st, &new, depth),
            "table" => {
                self.flush(st);
                let from = self.page.blocks.len();
                self.tables.push(vec![]);
                self.children(h, &new, depth);
                self.flush(&new);
                let rows = self.tables.pop().unwrap_or_default();
                self.end_table(&rows);
                self.button(h, from);
            }
            "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "aside" | "nav" | "center" | "tbody" | "thead"
            | "tfoot" | "td" | "th" | "caption" | "dl" | "dt" | "dd" | "figure" | "figcaption" | "fieldset" | "form" | "legend"
            | "details" | "summary" => {
                // The number of an item stands before its first paragraph
                let marker = if self.spans.is_empty() { self.marker.take() } else { None };
                self.flush(st);
                self.marker = marker;
                let from = self.page.blocks.len();
                let flex = css(&style, "display").is_some_and(|d| d.ends_with("flex"));
                if flex && css(&style, "flex-direction").is_none_or(|d| !d.starts_with("column")) {
                    self.beside(h, &new, depth);
                } else {
                    self.children(h, &new, depth);
                    self.flush(&new);
                }
                if class.contains("msolistparagraph") {
                    self.word_item(from, &style);
                }
                self.button(h, from);
            }
            _ => match css(&style, "display").map(str::to_lowercase).as_deref() {
                Some("block" | "table" | "flex" | "grid" | "list-item" | "table-row") => self.block(h, st, &new, depth),
                // They stand apart, unless each is only a letter or a figure
                Some("inline-block" | "table-cell") if self.spans.last().is_some_and(|s| !s.text.ends_with(char::is_whitespace)) => {
                    let (flushes, last) = (self.flushes, self.spans.len() - 1);
                    let from = self.spans[last].text.len();
                    self.children(h, &new, depth);
                    if flushes != self.flushes {
                        return;
                    }
                    let mut long = 0;
                    let long = self.spans[last..].iter().any(|s| {
                        long += s.text.len();
                        long > from + 4
                    });
                    // Where it begins: in the same span, or in the next
                    let (i, at) = if self.spans[last].text.len() > from { (last, from) } else { (last + 1, 0) };
                    if long
                        && let Some(s) = self.spans.get_mut(i)
                        && s.text.get(at..).is_some_and(|t| !t.starts_with(char::is_whitespace))
                    {
                        s.text.insert(at, ' ');
                    }
                }
                _ => self.children(h, &new, depth),
            },
        }
    }

    /// A row in a table of figures stays on one line. Most tables in mail
    /// only place things, and their cells come after each other.
    fn table_row(&mut self, h: &Handle, before: &Style, st: &Style, depth: usize) {
        self.flush(before);
        let cells: Vec<Handle> = h
            .children
            .borrow()
            .iter()
            .filter(|c| matches!(&c.data, NodeData::Element { name, .. } if matches!(&*name.local, "td" | "th")) && !self.unseen(c))
            .cloned()
            .collect();
        if !self.row_of(&cells, st, depth) {
            self.children(h, st, depth);
        }
    }

    /// False if they are more than words and figures.
    fn row_of(&mut self, cells: &[Handle], st: &Style, depth: usize) -> bool {
        let short = cells.len() > 1 && cells.iter().all(|c| simple(c, 0).is_some_and(|n| n < 60) && !has_button(c, 0));
        if !short || self.in_cell || self.page.blocks.len() >= MAX_BLOCKS {
            return false;
        }
        let mut spans: Vec<Span> = vec![];
        let mut row = vec![];
        let mut column = 0;
        let marker = self.marker.clone();
        for c in cells {
            let mut st = st.clone();
            st.span.bold |= matches!(&c.data, NodeData::Element { name, .. } if &*name.local == "th");
            self.in_cell = true;
            match &c.data {
                NodeData::Element { name, .. } if matches!(&*name.local, "a" | "b" | "strong" | "i" | "em" | "span" | "font" | "small") => {
                    self.walk(c, &st, depth + 1);
                }
                _ => self.inline(c, &self.within(c, &st), depth + 1),
            }
            self.in_cell = false;
            self.marker.clone_from(&marker);
            let mut cell = std::mem::take(&mut self.spans);
            while cell.last().is_some_and(|s| s.text.trim().is_empty()) {
                cell.pop();
            }
            if let Some(l) = cell.last_mut() {
                l.text = l.text.trim_end().into();
            }
            if let Some(f) = cell.first_mut() {
                f.text = f.text.trim_start().into();
            }
            let over = attr(c, "colspan").and_then(|n| n.trim().parse().ok()).unwrap_or(1).clamp(1, MAX_COLUMNS);
            let columns = column..(column + over).min(MAX_COLUMNS);
            column = columns.end;
            if cell.iter().all(|s| s.text.trim().is_empty()) {
                continue;
            }
            if !spans.is_empty() {
                spans.push(Span { text: "  ·  ".into(), ..Span::default() });
            }
            let from = spans.len();
            spans.extend(cell);
            // Those that there is no room for stand in the last one
            if columns.is_empty() {
                match row.last_mut() {
                    Some(Cell { spans: s, .. }) => s.end = spans.len(),
                    None => row.push(Cell { spans: from..spans.len(), columns: MAX_COLUMNS - 1..MAX_COLUMNS, right: false }),
                }
                continue;
            }
            row.push(Cell { spans: from..spans.len(), columns, right: to_the_right(c, 0) });
        }
        if row.is_empty() {
            return true;
        }
        if let Some(t) = self.tables.last_mut() {
            t.push(self.page.blocks.len());
        }
        let kind = Kind::Row(Row { cells: row, widths: Arc::default(), letters: 0 });
        self.page.blocks.push(Block::Text { spans, kind, quote: st.quote });
        true
    }

    /// Its columns are as wide as what is in them, in all its rows.
    fn end_table(&mut self, rows: &[usize]) {
        // In letters: without a break in it, and its longest word
        let mut widths: Vec<(u16, u16)> = vec![];
        for over in [false, true] {
            for i in rows {
                let Block::Text { spans, kind: Kind::Row(r), .. } = &self.page.blocks[*i] else { continue };
                for c in r.cells.iter().filter(|c| (c.columns.len() > 1) == over) {
                    widths.resize(widths.len().max(c.columns.end), (0, 0));
                    let words: String = spans[c.spans.clone()].iter().map(|s| s.text.as_str()).collect();
                    let most = |all: &mut dyn Iterator<Item = &str>| all.map(|w| w.chars().count()).max().unwrap_or(0).clamp(2, 60) as u16;
                    let need = (most(&mut words.lines()), most(&mut words.split_whitespace()));
                    let last = c.columns.end - 1;
                    // What is over many columns only widens those that are empty
                    if !over || widths[c.columns.clone()].iter().all(|w| w.0 == 0) {
                        widths[last] = (widths[last].0.max(need.0), widths[last].1.max(need.1));
                    }
                }
            }
        }
        let one = widths.iter().filter(|w| w.0 > 0).count() < 2;
        let letters: u16 = widths.iter().map(|w| w.0).sum();
        let least: u16 = widths.iter().map(|w| w.1).sum();
        // Where there is not room for all, words are kept whole if they can be
        let share = |(all, word): &(u16, u16)| match letters {
            ..=SURE_ROOM => *all,
            _ if least >= SURE_ROOM => *word,
            _ => word + (u32::from(all - word) * u32::from(SURE_ROOM - least)).div_ceil(u32::from(letters - least)) as u16,
        };
        let widths: Arc<[u16]> = widths.iter().map(share).collect();
        for i in rows {
            let Block::Text { kind, .. } = &mut self.page.blocks[*i] else { continue };
            match kind {
                Kind::Row(r) if !one => (r.widths, r.letters) = (widths.clone(), letters),
                _ => *kind = Kind::Text,
            }
        }
    }

    /// Things that stand beside each other without a table. Rows that come
    /// after each other are as one.
    fn beside(&mut self, h: &Handle, st: &Style, depth: usize) {
        let parts: Vec<Handle> = h.children.borrow().iter().filter(|c| matches!(&c.data, NodeData::Element { .. })).cloned().collect();
        let named = |c: &Handle, all: &[&str]| matches!(&c.data, NodeData::Element { name, .. } if all.contains(&&*name.local));
        let seen: Vec<Handle> = parts.into_iter().filter(|c| !self.unseen(c) && !named(c, &NOT_SEEN)).collect();
        let more = seen.iter().any(|c| named(c, &["img", "ul", "ol", "li", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "blockquote", "pre"]));
        let words = |c: &Handle| matches!(&c.data, NodeData::Text { contents } if !contents.borrow().trim().is_empty());
        let from = self.page.blocks.len();
        self.tables.push(vec![]);
        let done = !more && !h.children.borrow().iter().any(words) && self.row_of(&seen, st, depth);
        let row = self.tables.pop().unwrap_or_default();
        if !done {
            for c in h.children.borrow().iter() {
                self.walk(c, st, depth + 1);
                self.flush(st);
            }
            return;
        }
        if from.checked_sub(1).is_none_or(|last| self.loose.last() != Some(&last)) || self.loose.len() > 40 {
            self.loose.clear();
        }
        self.loose.extend(row);
        let rows = self.loose.clone();
        self.end_table(&rows);
    }

    /// Word writes its lists as paragraphs that begin with a mark.
    fn word_item(&mut self, from: usize, style: &str) {
        if self.page.blocks.len() != from + 1 {
            return;
        }
        let Some(Block::Text { spans, kind: kind @ Kind::Text, .. }) = self.page.blocks.last_mut() else { return };
        let words: String = spans.iter().map(|s| s.text.as_str()).collect();
        let Some((mark, _)) = words.split_once(char::is_whitespace).filter(|(_, rest)| !rest.trim().is_empty()) else { return };
        // "12.", "a)" and "iv."
        let sign = mark.strip_suffix(['.', ')']).filter(|s| s.len() < 4 && !s.is_empty());
        let number = sign.is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit()) || s.len() == 1 || s.bytes().all(|b| b"ivx".contains(&b)));
        // A word can be a single letter too. Word has "o" for some of its marks
        let one = mark.chars().count() == 1 && (!mark.chars().all(char::is_alphanumeric) || mark == "o" && style.contains("mso-list"));
        if !one && !number || spans[0].text.chars().next().is_some_and(char::is_whitespace) {
            return;
        }
        let deep = style.split("level").nth(1).and_then(|l| l.chars().next()?.to_digit(10)).unwrap_or(1);
        *kind = Kind::Item(if number { mark.into() } else { "•".into() }, (deep.saturating_sub(1)).min(5) as u8);
        let mut left = mark.len();
        for s in spans.iter_mut() {
            let n = left.min(s.text.len());
            left -= n;
            s.text.drain(..n);
            if left == 0 {
                s.text = s.text.trim_start().into();
                if !s.text.is_empty() {
                    break;
                }
            }
        }
        spans.retain(|s| !s.text.is_empty());
    }

    /// What was within this was only a link, and it has a colour of its own.
    fn button(&mut self, h: &Handle, from: usize) {
        if self.page.blocks.len() != from + 1 || !painted(h) {
            return;
        }
        let Some(Block::Text { spans, kind: kind @ Kind::Text, .. }) = self.page.blocks.last_mut() else { return };
        let link = spans.iter().find_map(|s| s.link.clone());
        let words = |s: &&Span| !s.text.trim().is_empty();
        let n: usize = spans.iter().map(|s| s.text.chars().count()).sum();
        if link.is_some() && n <= 45 && spans.iter().filter(words).all(|s| s.link == link && !s.text.contains('\n')) {
            *kind = Kind::Button;
        }
    }

    fn new_line(&mut self) {
        if self.spans.last().is_some_and(|s| !s.text.ends_with('\n')) {
            self.spans.push(Span { text: "\n".into(), ..Span::default() });
        }
    }

    /// A cell, with its paragraphs as lines.
    fn inline(&mut self, h: &Handle, st: &Style, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for c in h.children.borrow().iter() {
            let NodeData::Element { name, .. } = &c.data else {
                self.walk(c, st, depth + 1);
                continue;
            };
            let inner = self.within(c, st);
            match &*name.local {
                "p" | "div" | "center" | "table" | "tbody" | "thead" | "tfoot" | "tr" => {
                    if !self.unseen(c) {
                        self.new_line();
                        self.inline(c, &inner, depth + 1);
                        self.new_line();
                    }
                }
                "td" | "th" => {
                    if !self.unseen(c) {
                        // Also where letters outside of the cells have no size
                        if self.spans.last().is_some_and(|s| !s.text.ends_with(char::is_whitespace)) {
                            self.spans.push(Span { text: " ".into(), ..Span::default() });
                        }
                        self.inline(c, &inner, depth + 1);
                    }
                }
                "br" => self.new_line(),
                // Above the row
                "img" => {
                    let words = std::mem::take(&mut self.spans);
                    self.walk(c, st, depth + 1);
                    self.spans = words;
                }
                _ => self.walk(c, st, depth + 1),
            }
        }
    }

    fn picture(&mut self, h: &Handle, st: &Style, style: &str, hidden: bool) {
        let Some(src) = attr(h, "src").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else { return };
        let low = style.to_lowercase();
        let side = |k: &str| css(&low, k).and_then(number).or_else(|| attr(h, k).as_deref().and_then(number));
        let (w, height) = (side("width"), side("height"));
        let remote = links::allowed(&src).filter(|u| u.scheme() != "mailto");
        let most = ["max-width", "max-height"].map(|k| css(&low, k).filter(|v| !v.ends_with('%')).and_then(number));
        let tiny = [w, height].iter().chain(&most).flatten().any(|n| *n <= 3.0);
        if hidden || tiny || remote.as_ref().is_some_and(|u| is_beacon(u.as_str())) {
            if let Some(host) = remote.as_ref().and_then(|u| u.host_str()) {
                let who = links::owner(host);
                // A thin line is not a spy; one with an address of its own is
                let line = tiny && [w, height].iter().flatten().any(|m| *m > 10.0);
                if !line && self.page.trackers.len() < MAX_TRACKERS && !self.page.trackers.contains(&who) {
                    self.page.trackers.push(who);
                }
            }
            return;
        }
        let source = if let Some(id) = src.strip_prefix("cid:") {
            Source::Cid(id.trim_matches(['<', '>']).to_string())
        } else if let Some(d) = src.strip_prefix("data:") {
            let Some(b) = data(d) else { return };
            Source::Data(b)
        } else if let Some(u) = remote {
            Source::Remote(u.into())
        } else {
            return;
        };
        self.flush(st);
        let alt = crate::address::clean(&attr(h, "alt").unwrap_or_default()).trim().chars().take(200).collect();
        self.page.blocks.push(Block::Image { source, alt, link: st.span.link.clone(), width: w.filter(|w| *w > 3.0) });
    }
}

/// Links after each other are not seen as one: the space is not in them.
fn told_apart(spans: Vec<Span>) -> Vec<Span> {
    let mut v: Vec<Span> = Vec::with_capacity(spans.len());
    for mut s in spans {
        if let Some(last) = v.last_mut()
            && last.link.is_some()
            && s.link.is_some()
            && last.link != s.link
        {
            let (a, b) = (last.text.trim_end_matches(' ').len(), s.text.trim_start_matches(' ').len());
            if a > 0 && b > 0 && (a < last.text.len() || b < s.text.len()) {
                last.text.truncate(a);
                s.text.drain(..s.text.len() - b);
                v.push(Span { text: " ".into(), ..Span::default() });
            }
        }
        v.push(s);
    }
    v
}

/// Whether the words of a cell stand at its right side. Some say so for the
/// paragraph in it.
fn to_the_right(h: &Handle, depth: usize) -> bool {
    let style = attr(h, "style").unwrap_or_default();
    match css(&style, "text-align").map(String::from).or(attr(h, "align")) {
        Some(a) => a.eq_ignore_ascii_case("right") || a.eq_ignore_ascii_case("end"),
        None if depth > 2 => false,
        None => {
            h.children.borrow().iter().find(|c| matches!(&c.data, NodeData::Element { .. })).is_some_and(|c| to_the_right(c, depth + 1))
        }
    }
}

/// Whether it has a colour behind it that is more than a shade of paper.
fn painted(h: &Handle) -> bool {
    let named = |c: &str| c.starts_with("btn") || c.starts_with("button") || c.ends_with("-btn") || c.ends_with("-button");
    if attr(h, "class").is_some_and(|c| c.to_lowercase().split_whitespace().any(named)) {
        return true;
    }
    let style = attr(h, "style").unwrap_or_default();
    let behind = css(&style, "background-color").or(css(&style, "background")).map(String::from).or_else(|| attr(h, "bgcolor"));
    behind.and_then(|b| ink(&b)).is_some_and(|c| {
        let (most, least) = (c.iter().max().unwrap_or(&0), c.iter().min().unwrap_or(&0));
        most - least > 60 || *most < 150
    })
}

fn ink(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().to_lowercase();
    if let Some(x) = s.strip_prefix('#') {
        let x = x.split(|c: char| !c.is_ascii_hexdigit()).next()?;
        let part = |i: usize, n: usize| u8::from_str_radix(x.get(i..i + n)?, 16).ok();
        return match x.len() {
            3 => Some([part(0, 1)? * 17, part(1, 1)? * 17, part(2, 1)? * 17]),
            6 => Some([part(0, 2)?, part(2, 2)?, part(4, 2)?]),
            _ => None,
        };
    }
    if let Some(x) = s.strip_prefix("rgb(") {
        let mut n = x.split([',', ')', ' ']).filter(|p| !p.is_empty()).map(str::parse);
        return Some([n.next()?.ok()?, n.next()?.ok()?, n.next()?.ok()?]);
    }
    Some(match s.split_whitespace().next()? {
        "black" => [0, 0, 0],
        "blue" | "navy" | "royalblue" | "dodgerblue" => [0, 80, 220],
        "red" | "crimson" | "darkred" | "tomato" => [200, 20, 20],
        "green" | "darkgreen" | "seagreen" | "teal" => [0, 128, 60],
        "orange" | "darkorange" => [255, 140, 0],
        "purple" | "indigo" => [120, 0, 130],
        _ => return None,
    })
}

fn has_button(h: &Handle, depth: usize) -> bool {
    fn has_link(h: &Handle, depth: usize) -> bool {
        let one = |c: &Handle| matches!(&c.data, NodeData::Element { name, .. } if &*name.local == "a") || has_link(c, depth + 1);
        depth < 12 && h.children.borrow().iter().any(one)
    }
    let link = matches!(&h.data, NodeData::Element { name, .. } if &*name.local == "a");
    painted(h) && (link || has_link(h, depth)) || depth < 12 && h.children.borrow().iter().any(|c| has_button(c, depth + 1))
}

/// What is in these is not for the reader, or cannot be shown.
const NOT_SEEN: [&str; 23] = [
    "script", "style", "head", "title", "meta", "link", "template", "noscript", "iframe", "object", "embed", "applet", "svg", "math",
    "canvas", "video", "audio", "select", "textarea", "input", "datalist", "frame", "frameset",
];

/// How many letters a cell has, if it has only words.
fn simple(h: &Handle, depth: usize) -> Option<usize> {
    if depth > 12 {
        return None;
    }
    let mut n = 0;
    for c in h.children.borrow().iter() {
        n += match &c.data {
            NodeData::Text { contents } => contents.borrow().trim().chars().count(),
            NodeData::Element { name, .. } => match &*name.local {
                "img" if attr(c, "width").as_deref().and_then(number).is_some_and(|w| w <= 120.0) => 0,
                "img" | "ul" | "ol" | "h1" | "h2" | "h3" | "hr" | "blockquote" | "pre" => return None,
                _ => simple(c, depth + 1)?,
            },
            _ => 0,
        };
    }
    Some(n)
}

/// Rules for small screens and the like hide what others see.
fn without_at_rules(sheet: &str) -> String {
    let mut out = String::new();
    let mut rest = sheet;
    while let Some(i) = rest.find('@') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(open) = rest.find(['{', ';']) else { return out };
        if rest.as_bytes()[open] == b';' {
            rest = &rest[open + 1..];
            continue;
        }
        let mut depth = 0;
        let end = rest.char_indices().find(|(_, c)| {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => return false,
            }
            depth == 0
        });
        let Some((end, _)) = end else { return out };
        rest = &rest[end + 1..];
    }
    out + rest
}

fn data(d: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let (head, body) = d.split_once(',')?;
    if !head.starts_with("image/") || !head.ends_with(";base64") {
        return None;
    }
    let body: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

/// Addresses that the services for mass mail use to see who has read.
fn is_beacon(url: &str) -> bool {
    static KNOWN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(/track/open|/open\.aspx|/wf/open|/e/o/|/o\.gif|/open\.gif|/pixel(\.gif|\.png|/|\?)|/beacon|/trk\?|/oo/|list-manage\.com/track|mailtrack\.io|mandrillapp\.com/track|sendgrid\.net/(wf|ls)/|hubspotemail\.net/|t\.yesware\.com|mailstat\.us|getnotify\.com|pstmrk\.it/open|google-analytics\.com|/emimp/|awstrack\.me/i0|app\.link/.*open|streak\.com|sparkpostmail\.com/q/|customeriomail\.com/e/o|klclick\d*\.com/.*open|/spacer\.gif\?.)",
        )
        .expect("a rule")
    });
    KNOWN.is_match(url)
}

// ── As the sender made it ───────────────────────────────────────────────

/// The message for the user's browser, where it can look as it was made: a
/// page without scripts, forms and frames, and with rules that keep the
/// browser from running or fetching anything.
pub fn original(html: &str, title: &str, pictures: bool) -> String {
    crate::safely::safely(|| cleaned(html, title, pictures)).unwrap_or_default()
}

fn cleaned(html: &str, title: &str, pictures: bool) -> String {
    // The cleaner takes four times as long for twice as many
    let html = if html.matches('&').count() > 200_000 || from_html(html).cut { "" } else { html };
    let clean = ammonia::Builder::default()
        .add_tags(["style", "font", "center"])
        .rm_clean_content_tags(["style"])
        .add_generic_attributes([
            "style",
            "class",
            "width",
            "height",
            "align",
            "valign",
            "bgcolor",
            "color",
            "border",
            "cellpadding",
            "cellspacing",
            "dir",
        ])
        .add_tag_attributes("font", ["face", "size"])
        .url_schemes(["https", "http", "mailto", "data"].into())
        .link_rel(Some("noopener noreferrer nofollow"))
        .clean(html)
        .to_string();
    page(title, &clean, if pictures { "data: https:" } else { "data:" })
}

/// A letter on paper.
#[derive(Debug, Default)]
pub struct Sheet {
    /// Who wrote it to whom, and when.
    pub head: Vec<(&'static str, String)>,
    pub page: Page,
    /// Those that are shown, as addresses that hold the whole picture, by the
    /// number of their block.
    pub pictures: HashMap<usize, String>,
    /// Also what is answered.
    pub quoted: bool,
}

/// All that runs in the page.
const PRINT: &str = "addEventListener('load',()=>setTimeout(()=>print()))";

/// Letters for paper. The browser is the one that prints, or makes a PDF.
pub fn printed(title: &str, note: &str, sheets: &[Sheet]) -> String {
    use base64::Engine as _;
    use sha2::Digest as _;
    let mut out = format!(
        "<style>body{{font:11pt/1.5 sans-serif;max-width:46em;margin:2em auto;padding:0 1em;overflow-wrap:anywhere;color:#000;background:#fff}}h1{{font-size:16pt;margin:0 0 .6em}}h2,h3,h4{{font-size:13pt;margin:1em 0 .4em;break-after:avoid}}h3,h4{{font-size:11pt}}table{{border-bottom:1px solid #999;padding-bottom:.8em;margin-bottom:1.2em;width:100%;break-after:avoid;break-inside:avoid}}article+article{{margin-top:2em;border-top:2px solid #000;padding-top:1em}}td:first-child{{color:#666;padding-right:1.2em;vertical-align:top;white-space:nowrap}}td:last-child{{width:100%}}p{{margin:0 0 .8em;white-space:pre-wrap}}p.i{{display:flex;gap:.6em;margin:0 0 .2em}}p.i+p:not(.i){{margin-top:.8em}}div.r{{display:flex;gap:1.5em;border-bottom:1px solid #ddd;padding:.25em 0;white-space:pre-wrap;break-inside:avoid}}div.r span{{min-width:0}}div.r+p{{margin-top:.8em}}pre{{font:9.5pt/1.4 monospace;white-space:pre-wrap}}blockquote{{margin:0 0 .8em;padding-left:1em;border-left:3px solid #bbb;color:#444}}img{{max-width:100%;max-height:22cm;break-inside:avoid}}small{{color:#666}}hr{{border:0;border-top:1px solid #bbb}}@media print{{body{{margin:0;max-width:none;padding:0}}}}</style><h1>{}</h1>",
        escaped(title)
    );
    if !note.is_empty() {
        let _ = write!(out, "<p><small>{}</small></p>", escaped(note));
    }
    for s in sheets {
        out.push_str("<article><table>");
        for (what, value) in s.head.iter().filter(|(_, v)| !v.is_empty()) {
            let _ = write!(out, "<tr><td>{}</td><td>{}</td></tr>", escaped(what), escaped(value));
        }
        out.push_str("</table>");
        s.write(&mut out);
        out.push_str("</article>");
    }
    let _ = write!(out, "<script>{PRINT}</script>");
    let hash = base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(PRINT));
    page(title, &out, &format!("data:; script-src 'sha256-{hash}'"))
}

impl Sheet {
    fn write(&self, out: &mut String) {
        let end = if self.quoted { self.page.blocks.len() } else { self.page.quoted.unwrap_or(self.page.blocks.len()) };
        let mut deep = 0;
        for (i, b) in self.page.blocks[..end].iter().enumerate() {
            let to = if let Block::Text { quote, .. } = b { (*quote).min(MAX_QUOTE) } else { deep };
            for _ in deep..to {
                out.push_str("<blockquote>");
            }
            for _ in to..deep {
                out.push_str("</blockquote>");
            }
            deep = to;
            match b {
                Block::Rule => out.push_str("<hr>"),
                Block::Image { alt, width, .. } => match self.pictures.get(&i) {
                    Some(p) => {
                        let wide = width.map(|w| format!(" width=\"{}\"", w.round())).unwrap_or_default();
                        let _ = write!(out, "<p><img src=\"{}\"{wide} alt=\"\"></p>", escaped(p));
                    }
                    None if alt.trim().is_empty() => {}
                    None => {
                        let _ = write!(out, "<p><small>[{}]</small></p>", escaped(alt));
                    }
                },
                Block::Text { spans, kind, .. } => {
                    let (from, to) = match kind {
                        Kind::Text | Kind::Button => ("<p>".into(), "</p>"),
                        Kind::Row(_) => ("<div class=r>".into(), "</div>"),
                        Kind::Heading(1) => ("<h2>".into(), "</h2>"),
                        Kind::Heading(2) => ("<h3>".into(), "</h3>"),
                        Kind::Heading(_) => ("<h4>".into(), "</h4>"),
                        Kind::Pre => ("<pre>".into(), "</pre>"),
                        Kind::Item(mark, deep) => {
                            let margin = 1.0 + 1.6 * f32::from((*deep).min(12));
                            (format!("<p class=i style=\"margin-left:{margin:.1}em\"><span>{}</span><span>", escaped(mark)), "</span></p>")
                        }
                    };
                    out.push_str(&from);
                    let cells = if let Kind::Row(r) = kind { r.cells.as_slice() } else { &[] };
                    for (i, s) in spans.iter().enumerate() {
                        if let Kind::Row(r) = kind {
                            let Some(c) = cells.iter().find(|c| c.spans.contains(&i)) else { continue };
                            if c.spans.start == i {
                                let wide: u16 = r.widths.get(c.columns.clone()).unwrap_or_default().iter().sum();
                                let _ = write!(out, "<span style=\"flex:{wide}{}\">", if c.right { ";text-align:right" } else { "" });
                            }
                        }
                        let marks = [(s.bold, "b"), (s.italic, "i"), (s.strike, "s"), (s.code, "code")];
                        for (_, m) in marks.iter().filter(|m| m.0) {
                            let _ = write!(out, "<{m}>");
                        }
                        out.push_str(&escaped(&s.text));
                        for (_, m) in marks.iter().rev().filter(|m| m.0) {
                            let _ = write!(out, "</{m}>");
                        }
                        if spans.get(i + 1).is_none_or(|n| n.link != s.link)
                            && let Some(place) = leads_to(s)
                        {
                            let _ = write!(out, " <small>[{}]</small>", escaped(&place));
                        }
                        if cells.iter().any(|c| c.spans.end == i + 1) {
                            out.push_str("</span>");
                        }
                    }
                    out.push_str(to);
                }
            }
        }
        for _ in 0..deep {
            out.push_str("</blockquote>");
        }
        if end < self.page.blocks.len() {
            let _ = write!(out, "<p><small>[{}]</small></p>", crate::tr("Det som citeras skrivs inte ut", "What is quoted is not printed"));
        }
    }
}

/// The name of the place that a link leads to, unless its words say so. Never
/// the whole address, which may be a key.
fn leads_to(s: &Span) -> Option<String> {
    let url = links::allowed(s.link.as_deref()?)?;
    url.host_str().filter(|h| !s.text.contains(h)).map(String::from)
}

fn escaped(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(title: &str, body: &str, images: &str) -> String {
    let title = escaped(title);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src {images}; form-action 'none'; base-uri 'none'\"><meta name=\"referrer\" content=\"no-referrer\"><title>{title}</title></head><body>{body}</body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(html: &str) -> String {
        from_html(html).words(false, true)
    }

    #[test]
    fn paragraphs_lists_and_headings() {
        let p = from_html("<h1>Hej</h1><p>En <b>fet</b>  och\n <i>lutad</i> rad.</p><ul><li>ett<li><p>två</p><ol><li>djupt</ol></ul><hr>");
        assert_eq!(p.words(false, true), "Hej\n\nEn fet och lutad rad.\n\n• ett\n• två\n  1. djupt");
        assert!(matches!(&p.blocks[0], Block::Text { kind: Kind::Heading(1), .. }));
        let Block::Text { spans, .. } = &p.blocks[1] else { panic!() };
        assert!(spans[1].bold && spans[3].italic && !spans[0].bold);
        assert!(!matches!(p.blocks.last(), Some(Block::Rule)));
    }

    #[test]
    fn nothing_runs() {
        let s = words(
            "<script>alert(1)</script><style>p{}</style><iframe src=x>i</iframe><svg><script>x</script></svg><form action=x><input value=hej><p onclick=x>Kvar</p></form><object>o</object>",
        );
        assert_eq!(s, "Kvar");
        let p = from_html(
            "<a href='javascript:alert(1)'>klicka</a> <a href=' HTTPS://A.se/x '>bra</a><img src='file:///etc/passwd'><img src='x.png'>",
        );
        assert_eq!(p.links(), [("https://a.se/x".to_string(), "bra".to_string())]);
        assert!(p.remote().is_empty() && p.blocks.len() == 1);
    }

    #[test]
    fn what_is_hidden_stays_hidden() {
        for h in [
            "<div style='display:none'>X</div>",
            "<div style='Display : None !important;color:red'>X</div>",
            "<span style='font-size:0px'>X</span>",
            "<span style='font-size:1px;color:#fff'>X</span>",
            "<div style='max-height:0;overflow:hidden'>X</div>",
            "<p hidden>X</p>",
            "<div style='opacity:0'>X</div>",
            "<div style='font-size:0'><b>X</b><div style='font-size:1em'>X</div></div>",
            "<div style='font:0/0 a'>X</div><div style='font-size:1%'>X</div>",
            "<div style='color:transparent'><i>X</i></div><p style='color:rgba(0, 0, 0, 0)'>X</p>",
            "<style>.z{font-size:0} .w{color:transparent}</style><p class=z>X</p><p class='a w'>X</p>",
            "<style>.pre, .y{display:none!important}</style><div class='a pre'>X</div>",
        ] {
            assert_eq!(words(&format!("{h}<p>Synligt</p>")), "Synligt", "{h}");
        }
        // Lines and boxes that only the style makes
        assert_eq!(words("<span style='display:block'>Ett</span><span style='display:block'>Två</span>"), "Ett\n\nTvå");
        assert_eq!(words("<p style='white-space:pre-wrap'>Hej\n\nRad  ett\nrad två</p><p>a\nb</p>"), "Hej\n\nRad ett\nrad två\n\na b");
        let tile = |t: &str| format!("<span style='display:inline-block;width:30px'>{t}</span>");
        assert_eq!(words(&["4", "8", "2"].map(tile).concat()), "482");
        assert_eq!(words(&format!("<b>Hem</b>{}{}", tile("Om <b>oss</b>"), tile("Kontakt"))), "Hem Om oss Kontakt");
        let p = from_html("<a href='https://a.example/1'>Hem </a><a href='https://a.example/2'>Kontakt</a>");
        assert!(matches!(&p.blocks[0], Block::Text { spans, .. } if spans.len() == 3 && spans[1].link.is_none()), "{p:?}");
        // The size of a box is not that of what is in it
        for h in [
            "<td style='font-size:0px'><div style='font-size:16px'>A</div></td>",
            "<table><tr><td style='direction:ltr;font-size:0px;padding:20px 0'><div style='display:inline-block'><table><tr><td style='font-size:0'><div style='font-size:13px'>A</div></td></tr></table></div></td></tr></table>",
            "<div style='font:0/0 a'><p style='font:bold 14px/1.5 Arial'>A</p></div>",
            "<style>.z{font-size:0} .y,td{font-size:14px}</style><div class=z>X<p class=y>A</p></div>",
            "<style>.z{font-size:0} p{font-size:1rem}</style><div class=z><p>A</p></div>",
            "<div style='color:transparent'>X<span style='color:#000'>A</span></div>",
            "<div style='font-size:0'><font size=2>A</font></div>",
            "<p style='color:rgba(0,0,0,0.8);font-size:small'>A</p>",
        ] {
            assert_eq!(words(h), "A", "{h}");
        }
        let p = from_html("<div style='font-size:0'><img src='https://a.example/x.png' width=300></div>");
        assert_eq!(p.remote().len(), 1);
        // Hidden only on small screens
        assert_eq!(words("<style>@media (max-width:600px){.m{display:none}} .n{color:red}</style><p class=m>A</p>"), "A");
        assert_eq!(words("<p>a\u{200B}b\u{202E}c</p>"), "abc");
        assert_eq!(words("<p style='font-size:12px;opacity:0.9'>A</p>"), "A");
    }

    #[test]
    fn spies_are_counted_and_never_shown() {
        let p = from_html(
            "<p>Hej</p><img src='https://t.spion.se/a?id=1' width=1 height=1><img src='https://x.list-manage.com/track/open.php?u=1'>
             <img src='https://a.se/linje.png' width=600 height=1><img src='https://a.se/bild.png' width=300 alt='Ett\nhus'><img src='cid:<abc>'>
             <img src='https://b.spion.se/x' style='display:none'>",
        );
        assert_eq!(p.trackers, ["spion.se", "list-manage.com"]);
        assert_eq!(p.remote(), ["https://a.se/bild.png"]);
        assert!(p.blocks.iter().any(|b| matches!(b, Block::Image { alt, width: Some(300.0), .. } if alt == "Ett hus")));
        assert!(p.blocks.iter().any(|b| matches!(b, Block::Image { source: Source::Cid(c), .. } if c == "abc")));
    }

    #[test]
    fn tables() {
        assert_eq!(
            words("<table><tr><th>Vara</th><th>Pris</th></tr><tr><td>Kaffe</td><td><p>45 kr</p></td></tr></table>"),
            "Vara  ·  Pris\n\nKaffe  ·  45 kr"
        );
        let s = words(
            "<table><tr><td><table><tr><td><p>Ett</p><p>Två</p></td></tr></table></td><td><img src='https://a.se/x.png'></td></tr></table>",
        );
        assert_eq!(s, "Ett\n\nTvå");
        let p = from_html(
            "<table><thead><tr><th>Vara</th><th></th><th align=right>Pris</th></tr></thead><tbody>
             <tr><td><table><tr><td><img src='https://a.se/x.png' width=64></td><td><b>Ullsockor</b><br><span>Storlek 42</span></td></tr></table></td><td> </td><td style='text-align:right'><p>198,00 kr</p></td></tr>
             <tr><td colspan=2 align=right>Totalt</td><td>198,00 kr</td></tr></tbody></table><table><tr><td>&nbsp;</td><td>Ensam</td></tr></table>",
        );
        assert_eq!(p.words(false, true), "Vara  ·  Pris\n\nUllsockor Storlek 42  ·  198,00 kr\n\nTotalt  ·  198,00 kr\n\nEnsam");
        assert_eq!(p.remote(), ["https://a.se/x.png"]);
        let rows: Vec<&Row> =
            p.blocks.iter().filter_map(|b| if let Block::Text { kind: Kind::Row(r), .. } = b { Some(r) } else { None }).collect();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| *r.widths == [10, 0, 9]));
        assert_eq!(rows[1].cells[0], Cell { spans: 0..2, columns: 0..1, right: false });
        assert_eq!((rows[2].cells[0].columns.clone(), rows[2].cells[0].right, rows[1].cells[1].right), (0..2, true, true));
        // Many columns: no word is broken for the sake of a longer one
        let cells = ["Måndag", "Matematik 3c, sal 012 i huset", "Svenska", "Idrott och hälsa ute", "Träning med laget i Eriksdalshallen"];
        let p = from_html(&format!("<table><tr>{}</tr></table>", cells.map(|c| format!("<td>{c}</td>")).concat()));
        let Block::Text { kind: Kind::Row(r), .. } = &p.blocks[0] else { panic!() };
        assert!(
            r.widths[0] >= 6 && r.widths[2] >= 7 && r.widths[4] >= 14 && (50..70).contains(&r.widths.iter().sum::<u16>()),
            "{:?}",
            r.widths
        );
        assert_eq!(r.letters, 97);
        // Beside each other without a table
        let p = from_html(
            "<div style='display:flex'><span>Belopp</span><span style='text-align:right'>129,00 kr</span></div>
             <div style='display:flex'><b>Totalt att betala</b><b>129,00 kr</b></div><div style='display:flex'>Hej <b>du</b></div>",
        );
        assert_eq!(p.words(false, true), "Belopp  ·  129,00 kr\n\nTotalt att betala  ·  129,00 kr\n\nHej\n\ndu");
        assert!(matches!(&p.blocks[1], Block::Text { spans, .. } if spans[0].bold && spans[2].bold));
        for b in &p.blocks[..2] {
            assert!(matches!(b, Block::Text { kind: Kind::Row(r), .. } if *r.widths == [17, 9]), "{b:?}");
        }
        let word = "<p class=MsoListParagraph style='mso-list:l0 level2 lfo1'><span style='font-family:Symbol'>·<span>&nbsp;&nbsp;&nbsp; </span></span><b>Norr</b> växer</p><p class=MsoListParagraph>1.<span>&nbsp; </span>Ett</p><p class=MsoListParagraph>Vanlig text</p>";
        let p = from_html(word);
        assert_eq!(p.words(false, true), "• Norr växer\n1. Ett\n\nVanlig text");
        // However many it says that there are
        let p =
            from_html(&format!("<table><tr><td colspan=99999999999>a</td><td colspan=9999>b</td>{}</tr></table>", "<td>c</td>".repeat(50)));
        assert!(p.words(false, true).starts_with('a'));
    }

    #[test]
    fn cells_and_what_is_in_them() {
        let all = |h: &str| from_html(h).words(false, true);
        let sent = |h: &str| from_html(h).for_letter(|_| None).unwrap();
        // Hidden in a cell, and in what is like one
        for h in [
            "<table><tr><td>Kaffe</td><td>45 kr</td><td style='font-size:0'>dold</td></tr></table>",
            "<table><tr><td>Kaffe</td><td>45 kr<div style='color:transparent'>dold</div></td></tr></table>",
            "<table><tr><td>Kaffe</td><td>45 kr<p style='color:rgb(0 0 0 / 0)'>dold</p></td></tr></table>",
            "<style>.x{font-size:0}</style><table><tr><td>Kaffe</td><td>45 kr</td><td class=x>dold</td></tr></table>",
            "<div style='display:flex'><div>Kaffe</div><div>45 kr</div><div style='font-size:0'>dold</div></div>",
            "<div style='display:flex'><style>.dold{color:red}</style><div>Kaffe</div><div>45 kr</div><script>dold()</script></div>",
        ] {
            assert_eq!(all(h), "Kaffe  ·  45 kr", "{h}");
            assert!(!sent(h).contains("dold"), "{h}");
        }
        // Seen, in what has no size itself
        for h in [
            "<table style='font-size:0'><tr><td style='font-size:14px'>Kaffe</td><td style='font-size:14px'>45 kr</td></tr></table>",
            "<style>td{font-size:14px} table{font-size:0}</style><table><tr><td>Kaffe</td><td>45 kr</td></tr></table>",
            "<table style='font-size:0'><tr><td><p style='font-size:14px'>Kaffe</p></td><td><div style='font-size:14px'>45 kr</div></td></tr></table>",
        ] {
            assert_eq!(all(h), "Kaffe  ·  45 kr", "{h}");
        }
        for c in ["#0000", "#11223300", "rgba(0,0,0,0.0)", "hsla(0,0%,0%,0)", "rgb(0 0 0 / 0%)", "transparent"] {
            assert_eq!(all(&format!("<p>Hej</p><p style='color:{c}'>dold</p>")), "Hej", "{c}");
        }
        let inner = "<table style='font-size:0'><tr><td style='font-size:14px'>1</td><td style='font-size:14px'>250 kr</td></tr></table>";
        assert_eq!(all(&format!("<table><tr><td>{inner}</td><td>x</td></tr></table>")), "1 250 kr  ·  x");
        assert_eq!(all("<table><tr><td><li>a</td><td>b</td></tr></table><p>Hej</p>"), "a  ·  b\n\nHej");
        assert_eq!(all("<div style='color:transparent'>a<span style='color:currentcolor'>dold</span></div><p>Hej</p>"), "Hej");
        for s in [
            "color:color(srgb 0 0 0)",
            "color:#000",
            "color:#1234",
            "color:rgba(0,0,0,.8)",
            "color:rgb(0,0,0)",
            "font-size:2vw",
            "font-size:0.5cm",
        ] {
            assert_eq!(all(&format!("<p style='{s}'>Hej</p>")), "Hej", "{s}");
        }
        // More columns than there is room for
        assert_eq!(all("<table><tr><td colspan=20>a</td><td>b</td><td>c</td></tr></table>"), "a  ·  b  ·  c");
        let days: String = (1..=31).map(|d| format!("<td>{d}</td>")).collect();
        assert!(all(&format!("<table><tr>{days}</tr></table>")).ends_with("30  ·  31"));
        // Lines in a cell stay in it
        let h = "<table><tr><td>Namn</td><td><span>Eva<br><br>Storgatan 1</span></td></tr></table>";
        assert_eq!((from_html(h).blocks.len(), all(h)), (1, "Namn  ·  Eva Storgatan 1".into()));
        // More than words beside each other
        let p = from_html("<div style='display:flex'><img src='https://a.example/b.png' width=600 alt='Bild'><div>Hej du</div></div>");
        assert!(matches!(p.blocks[..], [Block::Image { .. }, Block::Text { .. }]), "{p:?}");
        let p = from_html("<div style='display:flex'><blockquote>Förr</blockquote><div>Nu</div></div>");
        assert!(matches!(p.blocks[..], [Block::Text { quote: 1, .. }, Block::Text { quote: 0, .. }]), "{p:?}");
        // Boxes in the line, with whatever in them
        let ib = |s: &str| all(&format!("<div>x<span style='display:inline-block'>{s}</span></div>"));
        assert_eq!(ib("<p>a</p>åäöåäö"), "x\n\na\n\nåäöåäö");
        assert_eq!(ib("Kaffe<br><br>åäöåäö"), "x Kaffe\n\nåäöåäö".replace("x K", "xK"));
        assert_eq!(
            (ib("Kaffe").as_str(), ib("<b>Kaffe</b>").as_str(), ib(" Kaffe").as_str(), ib("å").as_str()),
            ("x Kaffe", "x Kaffe", "x Kaffe", "xå")
        );
        // Word's paragraphs that only are further in
        for s in ["I maj åker vi till Rom", "5 personer kommer", "Å andra sidan är det bra"] {
            assert_eq!(all(&format!("<p class=MsoListParagraph>{s}</p>")), s);
        }
        let p = from_html("<p>Hej</p><img src='https://a.example/x.png?u=sam' style='max-width:1px'>");
        assert_eq!((p.blocks.len(), p.trackers.len()), (1, 1));
    }

    #[test]
    fn buttons() {
        let is = |html: &str| -> Vec<bool> {
            let p = from_html(html);
            p.blocks.iter().map(|b| matches!(b, Block::Text { kind: Kind::Button, .. })).collect()
        };
        let a = "<a href='https://a.se/'>Följ din order</a>";
        assert_eq!(is(&format!("<p>Hej</p><table><tr><td bgcolor='#0a7'>{a}</td></tr></table><p>Då</p>")), [false, true, false]);
        assert_eq!(is(&format!("<div style='background:#112233 url(x)'><p>{a}</p></div>")), [true]);
        assert_eq!(
            is("Tryck <a href='https://a.se/' style='background-color: rgb(200, 0, 0);padding:9px'>här</a> nu"),
            [false, true, false]
        );
        assert_eq!(
            is(&format!(
                "<table><tr><td><a href='https://a.se/' style='background:red'>Ja</a></td><td style='background:#c00'>{a}</td></tr></table>"
            )),
            [true, true]
        );
        assert_eq!(is(&format!("<table class='btn btn-primary'><tr><td>{a}</td></tr></table>")), [true]);
        // Some lay out all of the letter in such
        let p =
            from_html("<table><tr><th class=columns><p>Hej</p><p>Vi ses</p></th></tr></table><table><tr><th>A</th><th>B</th></tr></table>");
        let bold: Vec<bool> = p.blocks.iter().map(|b| matches!(b, Block::Text { spans, .. } if spans[0].bold)).collect();
        assert_eq!(bold, [false, false, true]);
        // Paper, words around it, or nowhere to go
        assert_eq!(is(&format!("<td bgcolor=#f4f4f4>{a}</td><div style='background:#fff'>{a}</div>")), [false, false]);
        assert_eq!(is(&format!("<div style='background:#000'>Eller {a}</div><div style='background:#000'>Hej</div>")), [false, false]);
    }

    #[test]
    fn what_was_answered() {
        let gmail = "<div>Ja tack!</div><div class='gmail_quote'><div class=gmail_attr>On Mon Anna wrote:</div><blockquote class='gmail_quote'>Vill du?</blockquote></div>";
        let p = from_html(gmail);
        assert_eq!(p.words(false, false), "Ja tack!");
        assert!(p.words(false, true).contains("> Vill du?"));
        let outlook = "<div>Okej.</div><hr><div><b>Från:</b> Bo<br><b>Skickat:</b> den 1 maj<br></div><div>Gammalt</div>";
        assert_eq!(from_html(outlook).words(false, false), "Okej.");
        let p = from_text("Hej!\n\nDet låter bra.\n\nDen 1 maj 2026 kl. 10:00 skrev Anna Ek <a@b.se>:\n> Ska vi ses?\n> > Ja\n");
        assert_eq!(p.words(false, false), "Hej!\n\nDet låter bra.");
        // Nothing but a quote is all there is to read
        assert!(from_text("> bara\n> citat").quoted.is_none());
        // An answer between the lines is not hidden
        assert_eq!(from_text("> fråga\n\nsvar\n\n> mer").quoted, Some(2));
    }

    #[test]
    fn links_in_plain_text() {
        let p = from_text("Se https://a.se/x(1). Eller (www.b.se/y), eller skriv till a@c.se!");
        let l: Vec<String> = p.links().into_iter().map(|l| l.0).collect();
        assert_eq!(l, ["https://a.se/x(1)", "https://www.b.se/y", "mailto:a@c.se"]);
        assert_eq!(
            from_html("<a href='https://a.se/hemlig?nyckel=1'>Återställ</a>").words(true, true),
            format!("Återställ [{} a.se]", crate::tr("länk:", "link:"))
        );
    }

    #[test]
    fn deep_and_large_ones_do_no_harm() {
        for (what, html) in [
            ("deep", "<div>".repeat(100_000) + "x"),
            ("bold", "<b>".repeat(20_000) + "x"),
            ("links", "<a href='https://a.se'><p>".repeat(20_000)),
            ("tables", "<table><tr><td>".repeat(20_000)),
            ("large", "<p>å</p>".repeat(200_000)),
            ("rows", "<table>".to_string() + &"<tr><td>a<td>b<td bgcolor=red>c</tr>".repeat(60_000)),
            ("beside", "<div style='display:flex'><b>a</b><b>b</b></div>".repeat(40_000)),
            ("within", "<div style='display:flex;background:red'><p><a href='https://a.se'>".repeat(10_000)),
            ("cells", "<table><tr><td>a</td><td>".repeat(10_000)),
            ("lists", "<p class=MsoListParagraph>1. ".repeat(50_000)),
            ("brackets", "https://a.se/((((((((((".to_string() + &"]".repeat(100_000)),
        ] {
            let t = std::time::Instant::now();
            assert!(from_html(&html).blocks.len() <= MAX_BLOCKS, "{what}");
            assert!(t.elapsed() < MAX_TIME * 4, "{what}: {:?}", t.elapsed());
        }
        for s in ["", "<", "<a href=", "\0", "<img src=data:image/png;base64,x>", "<style>@media{", "<style>@"] {
            from_html(s);
        }
    }

    #[test]
    fn the_original_is_kept_in_check() {
        let s = original(
            "<html><head><meta http-equiv=refresh content='0;url=https://x'></head><script>x()</script><base href=//e><p style='color:red' onclick=y>Hej</p><img src=https://a.se/b.png><form><input></form>",
            "</title><script>",
            false,
        );
        assert!(s.contains("img-src data:;") && s.contains("color:red") && s.contains("default-src 'none'"));
        for bad in ["<script", "onclick", "refresh", "<base", "<form", "<input"] {
            assert!(!s.contains(bad), "{bad}");
        }
        assert!(original("", "", true).contains("img-src data: https:"));
    }

    #[test]
    fn for_paper() {
        let page = from_html(
            "<h1>Rubrik</h1><p>Hej <b><i>du</i></b> <a href='https://a.example/x'>här</a></p><script>x</script><ul><li>1 &lt; 2</ul><img src='cid:a' width=50><img src='https://b.example/x.png' alt='Ett &quot;hus'><blockquote>Då<blockquote>Förr</blockquote></blockquote>",
        );
        let at = page.blocks.iter().position(|b| matches!(b, Block::Image { .. })).unwrap();
        let head = vec![("Från", "Eva <eva@a.example>".to_string()), ("Kopia", String::new())];
        let one =
            |quoted| Sheet { head: head.clone(), page: page.clone(), pictures: [(at, "data:image/png;base64,AA==".into())].into(), quoted };
        let s = printed("<b>Ämne</b>", "", &[one(true), one(false)]);
        for has in [
            "<h1>&lt;b&gt;Ämne&lt;/b&gt;</h1>",
            "Eva &lt;eva@a.example&gt;",
            "<h2>Rubrik</h2>",
            "<b><i>du</i></b>",
            "här <small>[a.example]</small>",
            "1 &lt; 2</span></p>",
            "<img src=\"data:image/png;base64,AA==\" width=\"50\"",
            "[Ett &quot;hus]",
            "<blockquote><p>Då</p><blockquote><p>Förr</p></blockquote></blockquote></article>",
            "default-src 'none'",
            "script-src 'sha256-",
        ] {
            assert!(s.contains(has), "{has}\n{s}");
        }
        assert!(!s.contains("Kopia") && s.matches("<script").count() == 1 && s.matches("Rubrik").count() == 2 && !s.contains("b.example"));
    }
}
