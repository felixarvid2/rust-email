//! The words in a PDF. It only says where on the page to draw which letters,
//! so what is a word, a line or a cell has to be seen from the places.

use std::collections::HashMap;
use std::rc::Rc;

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Encoding, Object, Stream};

use super::MOST;

const MOST_PAGES: usize = 200;
/// Drawings inside drawings.
const MOST_WITHIN: usize = 5;

pub fn words(file: &[u8]) -> Option<String> {
    let doc = Document::load_mem(file).ok()?;
    let mut page = Page { doc: &doc, out: String::new(), end: None, within: vec![], fonts: HashMap::new() };
    for id in doc.get_pages().into_values().take(MOST_PAGES) {
        page.end = None;
        // One page can be odd though the others are not
        let fonts = doc.get_page_fonts(id).unwrap_or_default();
        let fonts = fonts.into_iter().map(|(n, d)| (n, page.font(d))).collect();
        let (own, others) = doc.get_page_resources(id).unwrap_or_default();
        let resources: Vec<&Dictionary> = own.into_iter().chain(others.iter().filter_map(|i| doc.get_dictionary(*i).ok())).collect();
        page.draw(&doc.get_page_content(id), &fonts, &resources, AS_IT_IS);
        page.out.push('\n');
        if page.out.len() > MOST * 4 {
            break;
        }
    }
    Some(page.out)
}

/// Turns and moves, as `a b c d e f` in the PDF.
type Matrix = [f64; 6];
const AS_IT_IS: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// First `a`, then `b`.
fn both(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

struct Font<'a> {
    encoding: Option<Encoding<'a>>,
    /// Two bytes for each letter.
    wide: bool,
    /// In thousandths of the size.
    widths: HashMap<u32, f64>,
    usual: f64,
    /// Whether the widths are told, or only guessed.
    known: bool,
}

impl<'a> Font<'a> {
    fn new(doc: &'a Document, d: &'a Dictionary) -> Self {
        let mut f = Self { encoding: d.get_font_encoding(doc).ok(), wide: false, widths: HashMap::new(), usual: 500.0, known: false };
        let kind = d.get(b"Subtype").and_then(Object::as_name).unwrap_or_default();
        let list = |d: &'a Dictionary, key: &[u8]| d.get_deref(key, doc).and_then(Object::as_array).ok();
        if kind == b"Type0" {
            f.wide = true;
            let below = list(d, b"DescendantFonts").and_then(|v| v.first()).and_then(|o| dictionary(doc, o));
            let Some(below) = below else { return f };
            f.known = true;
            f.usual = below.get_deref(b"DW", doc).ok().and_then(number).unwrap_or(1000.0);
            let mut v = list(below, b"W").map(Vec::as_slice).unwrap_or_default();
            // 7 [500 600] or 7 9 500
            while let [first, second, rest @ ..] = v {
                let Some(first) = number(first) else { break };
                let second = doc.dereference(second).map_or(second, |(_, o)| o);
                if let Ok(some) = second.as_array() {
                    f.widths.extend((first as u32..).zip(some.iter().filter_map(number)));
                    v = rest;
                } else {
                    let (Some(last), [w, rest @ ..]) = (number(second), rest) else { break };
                    if let Some(w) = number(w) {
                        f.widths.extend((first as u32..=(last as u32).min(0xffff)).map(|c| (c, w)));
                    }
                    v = rest;
                }
            }
        } else if kind != b"Type3"
            && let (Some(all), Some(first)) = (list(d, b"Widths"), d.get_deref(b"FirstChar", doc).ok().and_then(number))
        {
            f.known = true;
            f.widths = (first as u32..).zip(all.iter().map(|o| doc.dereference(o).map_or(o, |(_, o)| o)).filter_map(number)).collect();
        }
        f
    }
}

fn number(o: &Object) -> Option<f64> {
    o.as_float().ok().map(f64::from).filter(|n| n.is_finite())
}

fn dictionary<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a Dictionary> {
    doc.dereference(o).ok()?.1.as_dict().ok()
}

/// Where the last letter ended.
#[derive(Clone, Copy)]
struct End {
    x: f64,
    y: f64,
    /// Which way the line goes, and how large the letters are.
    along: (f64, f64),
    size: f64,
    /// How far off the place may be, in letters' size.
    unsure: f64,
}

#[derive(Clone, Copy)]
struct State<'f, 'a> {
    all: Matrix,
    font: Option<&'f Font<'a>>,
    size: f64,
    between: f64,
    between_words: f64,
    stretch: f64,
    leading: f64,
}

struct Page<'a> {
    doc: &'a Document,
    out: String,
    end: Option<End>,
    /// The drawings that are being drawn: none of them is drawn in itself.
    within: Vec<&'a Stream>,
    /// By where they are in the file. The same ones are used again and again.
    fonts: HashMap<*const Dictionary, Rc<Font<'a>>>,
}

impl<'a> Page<'a> {
    fn font(&mut self, d: &'a Dictionary) -> Rc<Font<'a>> {
        self.fonts.entry(std::ptr::from_ref(d)).or_insert_with(|| Rc::new(Font::new(self.doc, d))).clone()
    }

    fn draw(&mut self, content: &[u8], fonts: &HashMap<Vec<u8>, Rc<Font<'a>>>, resources: &[&'a Dictionary], all: Matrix) {
        let Ok(content) = Content::decode(content) else { return };
        let mut s = State { all, font: None, size: 1.0, between: 0.0, between_words: 0.0, stretch: 1.0, leading: 0.0 };
        let mut kept = vec![];
        let (mut line, mut at) = (AS_IT_IS, AS_IT_IS);
        for op in &content.operations {
            if self.out.len() > MOST * 4 {
                return;
            }
            let n = |i: usize| op.operands.get(i).and_then(number).unwrap_or(0.0);
            let matrix = || [n(0), n(1), n(2), n(3), n(4), n(5)];
            let mut down = |x: f64, y: f64, at: &mut Matrix| {
                line = both([1.0, 0.0, 0.0, 1.0, x, y], line);
                *at = line;
            };
            match op.operator.as_str() {
                "q" if kept.len() < 100 => kept.push(s),
                "Q" => s = kept.pop().unwrap_or(s),
                "cm" => s.all = both(matrix(), s.all),
                "BT" => (line, at) = (AS_IT_IS, AS_IT_IS),
                "Tf" => {
                    s.font = op.operands.first().and_then(|o| o.as_name().ok()).and_then(|f| fonts.get(f)).map(|f| &**f);
                    s.size = n(1);
                }
                "Tc" => s.between = n(0),
                "Tw" => s.between_words = n(0),
                "Tz" => s.stretch = n(0) / 100.0,
                "TL" => s.leading = n(0),
                "Tm" => {
                    line = matrix();
                    at = line;
                }
                "Td" => down(n(0), n(1), &mut at),
                "TD" => {
                    s.leading = -n(1);
                    down(n(0), n(1), &mut at);
                }
                "T*" => down(0.0, -s.leading, &mut at),
                "Tj" => self.show(&s, &mut at, op.operands.first()),
                "'" => {
                    down(0.0, -s.leading, &mut at);
                    self.show(&s, &mut at, op.operands.first());
                }
                "\"" => {
                    (s.between_words, s.between) = (n(0), n(1));
                    down(0.0, -s.leading, &mut at);
                    self.show(&s, &mut at, op.operands.get(2));
                }
                "TJ" => {
                    for o in op.operands.first().and_then(|o| o.as_array().ok()).into_iter().flatten() {
                        match number(o) {
                            Some(back) => at = both([1.0, 0.0, 0.0, 1.0, -back / 1000.0 * s.size * s.stretch, 0.0], at),
                            None => self.show(&s, &mut at, Some(o)),
                        }
                    }
                }
                "Do" if self.within.len() < MOST_WITHIN => {
                    if let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) {
                        self.within(name, resources, s.all);
                    }
                }
                _ => {}
            }
        }
    }

    /// Something that is drawn as a whole, and may have text in it.
    fn within(&mut self, name: &[u8], resources: &[&'a Dictionary], all: Matrix) {
        let doc = self.doc;
        let find = |d: &&'a Dictionary| dictionary(doc, d.get(b"XObject").ok()?)?.get_deref(name, doc).ok()?.as_stream().ok();
        let Some(stream) = resources.iter().find_map(find) else { return };
        let begun = self.within.iter().any(|w| std::ptr::eq(*w, stream));
        if begun || stream.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|k| k != b"Form") {
            return;
        }
        let Ok(content) = stream.decompressed_content().or_else(|_| Ok::<_, ()>(stream.content.clone())) else { return };
        let own = stream.dict.get(b"Resources").ok().and_then(|o| dictionary(doc, o));
        let resources: Vec<&Dictionary> = own.into_iter().chain(resources.iter().copied()).collect();
        let mut fonts = HashMap::new();
        for d in resources.iter().rev().filter_map(|d| dictionary(doc, d.get(b"Font").ok()?)) {
            fonts.extend(d.iter().filter_map(|(n, o)| Some((n.clone(), self.font(dictionary(doc, o)?)))));
        }
        let turned = stream.dict.get_deref(b"Matrix", doc).and_then(Object::as_array).ok();
        let turned: Vec<f64> = turned.into_iter().flatten().filter_map(number).collect();
        let all = both(turned.try_into().unwrap_or(AS_IT_IS), all);
        self.within.push(stream);
        self.draw(&content, &fonts, &resources, all);
        self.within.pop();
    }

    fn show(&mut self, s: &State, at: &mut Matrix, what: Option<&Object>) {
        let (Some(font), Some(Ok(bytes))) = (s.font, what.map(Object::as_str)) else { return };
        let Some(text) = font.encoding.as_ref().and_then(|e| Document::decode_text(e, bytes).ok()) else { return };
        let start = both(*at, s.all);
        let long = start[0].hypot(start[1]);
        let size = (s.size * long).abs();
        let codes: Vec<u32> = if font.wide {
            bytes.chunks(2).map(|b| b.iter().fold(0, |n, b| n << 8 | u32::from(*b))).collect()
        } else {
            bytes.iter().map(|b| u32::from(*b)).collect()
        };
        let mut moved = 0.0;
        for c in &codes {
            moved += font.widths.get(c).unwrap_or(&font.usual) / 1000.0 * s.size + s.between;
            if *c == 32 && !font.wide {
                moved += s.between_words;
            }
        }
        *at = both([1.0, 0.0, 0.0, 1.0, moved * s.stretch, 0.0], *at);
        let end = both(*at, s.all);
        if size <= 0.0 || !size.is_finite() || !end.iter().all(|n| n.is_finite()) {
            return;
        }
        if let Some(last) = self.end {
            let em = last.size.max(size);
            let (dx, dy) = (start[4] - last.x, start[5] - last.y);
            let along = (dx * last.along.0 + dy * last.along.1) / em;
            let across = (dx * last.along.1 - dy * last.along.0).abs() / em;
            let apart = self.out.ends_with(char::is_whitespace) || text.starts_with(char::is_whitespace);
            // What is a little higher or lower belongs to the line
            if across > 0.5 || along < -1.0 - last.unsure {
                self.out.push('\n');
            } else if along > 1.0 + last.unsure {
                self.out.push_str(" | ");
            } else if along > 0.15 + last.unsure && !apart {
                self.out.push(' ');
            }
        }
        self.out.push_str(&text);
        let unsure = if font.known { 0.0 } else { (0.35 + 0.07 * codes.len() as f64).min(3.0) };
        self.end = Some(End { x: end[4], y: end[5], along: (start[0] / long, start[1] / long), size, unsure });
    }
}

#[cfg(test)]
mod tests {
    use lopdf::dictionary;

    use super::*;

    /// A page with this drawn on it. `F` is a font that tells no widths, and
    /// each letter of `W` is half as wide as it is high.
    fn page(content: &str, within: &str) -> String {
        let mut doc = Document::with_version("1.4");
        let pages = doc.new_object_id();
        let plain = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding"
        });
        let told = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "Courier", "Encoding" => "WinAnsiEncoding",
            "FirstChar" => 32, "Widths" => vec![Object::from(500); 224]
        });
        let fonts = dictionary! { "Font" => dictionary! { "F" => plain, "W" => told } };
        let form = dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "Resources" => fonts.clone(), "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 5.into()]
        };
        let form = doc.add_object(Stream::new(form, within.as_bytes().to_vec()));
        let bytes: Vec<u8> = content.chars().map(|c| c as u8).collect();
        let content = doc.add_object(Stream::new(Dictionary::new(), bytes));
        let mut resources = fonts;
        resources.set("XObject", dictionary! { "X" => form });
        let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => content, "Resources" => resources });
        let all = dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 };
        doc.objects.insert(pages, Object::Dictionary(all));
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", root);
        let mut file = vec![];
        doc.save_to(&mut file).unwrap();
        words(&file).unwrap().trim().to_string()
    }

    #[test]
    fn lines_words_and_cells() {
        for (content, seen) in [
            (
                "BT /F 12 Tf 18 TL (Att betala: 412 kr) Tj T* (senast 30 december, \u{e5}ret ut) Tj ET",
                "Att betala: 412 kr\nsenast 30 december, året ut",
            ),
            (
                "BT /F 12 Tf 60 780 Td (2) Tj 60 0 Td (49,00) Tj -60 -18 Td (Att betala 412 kr) Tj 0 -18 Td (senast 30 december) Tj ET",
                "2 | 49,00\nAtt betala 412 kr\nsenast 30 december",
            ),
            // Every letter in its own place, and then a word
            ("BT /W 10 Tf (r) Tj 5 0 Td (\u{e4}) Tj 5 0 Td (k) Tj 8 0 Td (nu) Tj ET", "räk nu"),
            ("BT /F 10 Tf (W) Tj 9.4 0 Td (i) Tj 2.2 0 Td (l) Tj ET", "Wil"),
            // In pieces, with the turns and sizes that others use
            ("BT /W 1 Tf 10 0 0 10 5 700 Tm [(Fak) 20 (tura) -300 (nr) -4000 (7)] TJ ET", "Faktura nr | 7"),
            (
                "q 0.1 0 0 -0.1 0 842 cm BT /W 100 Tf 1 0 0 -1 50 90 Tm (ett) Tj ET BT /W 100 Tf 1 0 0 -1 225 90 Tm (tv\u{e5}) Tj ET Q",
                "ett två",
            ),
            ("BT /W 10 Tf 0 10 -10 0 50 50 Tm (upp) Tj 0 -12 Td (igen) Tj ET", "upp\nigen"),
            ("BT /W 10 Tf (m) Tj /W 6 Tf 0 4 Td 5 0 Td (2) Tj /W 10 Tf 0 -4 Td 5 0 Td (stor) Tj ET", "m2 stor"),
            // What is drawn as a whole, and what is not there
            ("BT /W 10 Tf 0 20 Td (f\u{f6}re) Tj ET /X Do /Y Do BT /Z 9 Tf (nej) Tj ET", "före\ninne"),
            ("BT /W 0 Tf (inget) Tj ET Q Q Tj Td cm", ""),
        ] {
            assert_eq!(page(content, "BT /W 10 Tf 0 0 Td (inne) Tj ET /X Do"), seen, "{content}");
        }
    }
}
