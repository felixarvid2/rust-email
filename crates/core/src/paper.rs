//! The words in files that come with mail: PDF, and what Word, Excel,
//! PowerPoint and LibreOffice write. A stranger has made them, so they are
//! read in a process of its own that is only given the file, and so much
//! memory and time. If it breaks, nothing else does.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

use crate::{address, tr};

/// What the program is started with to be that process.
pub const APART: &str = "--words-of-a-file";
/// Larger files are not read.
pub const LARGEST: u64 = 25_000_000;
const MOST_PAGES: usize = 200;
/// Letters that are taken from one file.
const MOST: usize = 120_000;
/// Bytes that one part of a file may become when it is unpacked.
const MOST_UNPACKED: u64 = 40_000_000;

/// Whether there may be words to read in a file with this name.
pub fn readable(name: &str, mime: &str) -> bool {
    let end = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    matches!(end.as_str(), "pdf" | "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "txt" | "md" | "csv") || mime == "application/pdf"
}

/// The words, read in a process of its own.
pub fn apart(file: &[u8]) -> Result<String, String> {
    let no = || tr("Filen går inte att läsa.", "The file cannot be read.").to_string();
    // Also when the program has been updated since it was started
    let mut c = Command::new("/proc/self/exe")
        .arg(APART)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    // It reads everything before it writes anything. If it has ended already
    // that is seen below
    let _ = c.stdin.take().map(|mut i| i.write_all(file));
    let out = c.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(no());
    }
    String::from_utf8(out.stdout).map_err(|_| no())
}

/// What that process does.
pub fn be_apart() -> std::process::ExitCode {
    use rustix::process::{Resource, Rlimit, setrlimit};
    let limits = [(Resource::As, 1 << 30), (Resource::Cpu, 10), (Resource::Core, 0), (Resource::Fsize, 0), (Resource::Nproc, 0)];
    for (what, n) in limits {
        if setrlimit(what, Rlimit { current: Some(n), maximum: Some(n) }).is_err() {
            return 1.into();
        }
    }
    let mut file = vec![];
    if std::io::stdin().take(LARGEST + 1).read_to_end(&mut file).is_err() {
        return 1.into();
    }
    match words(&file) {
        Some(s) if std::io::stdout().write_all(s.as_bytes()).is_ok() => 0.into(),
        _ => 1.into(),
    }
}

/// The words in it, or nothing if it is of no kind that is known here.
fn words(file: &[u8]) -> Option<String> {
    let s = if file.get(..1024.min(file.len()))?.windows(5).any(|w| w == b"%PDF-") {
        pdf(file)?
    } else if file.starts_with(b"PK") {
        office(file)?
    } else if file.contains(&0) {
        return None;
    } else {
        String::from_utf8(file.to_vec()).unwrap_or_else(|_| file.iter().map(|b| *b as char).collect())
    };
    Some(tidy(&s))
}

/// Without what cannot be seen, and many empty lines after each other.
fn tidy(s: &str) -> String {
    let (mut out, mut empty, mut size) = (String::new(), true, 0);
    for l in s.lines() {
        let l = address::clean(l);
        let l = l.trim().trim_end_matches([' ', '|']);
        if l.is_empty() {
            if !empty {
                out.push('\n');
            }
            empty = true;
            continue;
        }
        empty = false;
        for c in l.chars().take(MOST - size) {
            out.push(c);
            size += 1;
        }
        out.push('\n');
        if size == MOST {
            break;
        }
    }
    out.trim_end().to_string()
}

fn pdf(file: &[u8]) -> Option<String> {
    let doc = lopdf::Document::load_mem(file).ok()?;
    let mut s = String::new();
    for n in doc.get_pages().into_keys().take(MOST_PAGES) {
        // One page can be odd though the others are not
        if let Ok(p) = doc.extract_text(&[n]) {
            s.push_str(&p);
            s.push('\n');
        }
        if s.len() > MOST * 4 {
            break;
        }
    }
    Some(s)
}

/// The files of today are XML in a zip file.
fn office(file: &[u8]) -> Option<String> {
    let all = entries(file)?;
    let get = |name: &str| all.iter().find(|e| e.name == name).and_then(|e| unpack(file, e));
    if let Some(x) = get("word/document.xml") {
        return Some(running(&x, &["w:t"]));
    }
    if let Some(x) = get("content.xml") {
        return Some(running(&x, &["text:p", "text:h"]));
    }
    // sheet2.xml before sheet10.xml
    let numbered = |start: &str| {
        let mut v: Vec<(u32, &Entry)> =
            all.iter().filter_map(|e| Some((e.name.strip_prefix(start)?.strip_suffix(".xml")?.parse().ok()?, e))).collect();
        v.sort_by_key(|(n, _)| *n);
        v.into_iter().map(|(_, e)| e)
    };
    let slides: Vec<String> = numbered("ppt/slides/slide").filter_map(|e| Some(running(&unpack(file, e)?, &["a:t"]))).collect();
    if !slides.is_empty() {
        return Some(slides.join("\n\n"));
    }
    let shared = get("xl/sharedStrings.xml").map(|x| strings(&x)).unwrap_or_default();
    let mut left = MOST * 2;
    let sheets: Vec<String> = numbered("xl/worksheets/sheet").filter_map(|e| Some(sheet(&unpack(file, e)?, &shared, &mut left))).collect();
    (!sheets.is_empty()).then(|| sheets.join("\n\n"))
}

struct Entry {
    name: String,
    packed: bool,
    size: usize,
    at: usize,
}

fn number(b: &[u8], at: usize, bytes: usize) -> Option<usize> {
    Some(b.get(at..at.checked_add(bytes)?)?.iter().rev().fold(0, |n, b| n << 8 | usize::from(*b)))
}

/// What is in a zip file, from the list at its end.
fn entries(b: &[u8]) -> Option<Vec<Entry>> {
    let from = b.len().saturating_sub(66_000);
    let end = from + b[from..].windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let (count, mut at) = (number(b, end + 10, 2)?, number(b, end + 16, 4)?);
    let mut v = vec![];
    for _ in 0..count {
        if b.get(at..at.checked_add(4)?)? != b"PK\x01\x02" {
            return None;
        }
        let long = number(b, at + 28, 2)?;
        v.push(Entry {
            name: String::from_utf8_lossy(b.get(at + 46..at + 46 + long)?).into_owned(),
            packed: match number(b, at + 10, 2)? {
                0 => false,
                8 => true,
                _ => return None,
            },
            size: number(b, at + 20, 4)?,
            at: number(b, at + 42, 4)?,
        });
        at += 46 + long + number(b, at + 30, 2)? + number(b, at + 32, 2)?;
    }
    Some(v)
}

fn unpack(b: &[u8], e: &Entry) -> Option<String> {
    let start = e.at + 30 + number(b, e.at + 26, 2)? + number(b, e.at + 28, 2)?;
    let packed = b.get(start..start.checked_add(e.size)?)?;
    let mut out = vec![];
    if e.packed {
        // What came before something broke is better than nothing
        let _ = flate2::read::DeflateDecoder::new(packed).take(MOST_UNPACKED).read_to_end(&mut out);
    } else {
        out.extend_from_slice(packed);
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

enum Bit<'a> {
    Open(&'a str, &'a str),
    Close(&'a str),
    Text(&'a str),
}

/// Goes through XML. It is made by programs, so it is well-formed or not read.
fn walk<'a>(s: &'a str, mut f: impl FnMut(Bit<'a>)) {
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        if i > 0 {
            f(Bit::Text(&rest[..i]));
        }
        rest = &rest[i + 1..];
        let Some(end) = rest.find('>') else { return };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        if let Some(name) = tag.strip_prefix('/') {
            f(Bit::Close(name.trim()));
        } else if !tag.starts_with(['?', '!']) {
            let whole = tag.strip_suffix('/');
            let tag = whole.unwrap_or(tag);
            let (name, with) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
            f(Bit::Open(name, with));
            if whole.is_some() {
                f(Bit::Close(name));
            }
        }
    }
}

fn plain(s: &str, out: &mut String) {
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let known = rest.get(1..).and_then(|r| r.split_once(';')).filter(|(name, _)| name.len() < 10).and_then(|(name, after)| {
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let n = name.strip_prefix('#')?;
                    char::from_u32(n.strip_prefix('x').map_or_else(|| n.parse(), |h| u32::from_str_radix(h, 16)).ok()?)?
                }
            };
            Some((c, after))
        });
        match known {
            Some((c, after)) => {
                out.push(c);
                rest = after;
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
}

/// Text with paragraphs, and tables with a line for each row. `within`: the
/// tags that have words in them.
fn running(x: &str, within: &[&str]) -> String {
    let mut s = String::new();
    let (mut inside, mut cells) = (0_usize, 0_usize);
    walk(x, |b| match b {
        Bit::Open(n, _) => {
            inside += usize::from(within.contains(&n));
            match n {
                "w:tc" | "table:table-cell" | "a:tc" => cells += 1,
                "w:tab" | "text:tab" | "text:s" | "w:br" | "text:line-break" | "a:br" if cells > 0 => s.push(' '),
                "w:tab" | "text:tab" => s.push('\t'),
                "text:s" => s.push(' '),
                "w:br" | "text:line-break" | "a:br" => s.push('\n'),
                _ => {}
            }
        }
        Bit::Close(n) => {
            inside = inside.saturating_sub(usize::from(within.contains(&n)));
            match n {
                "w:p" | "text:p" | "text:h" | "a:p" => s.push(if cells > 0 { ' ' } else { '\n' }),
                "w:tc" | "table:table-cell" | "a:tc" => {
                    cells = cells.saturating_sub(1);
                    s.push_str("| ");
                }
                "w:tr" | "table:table-row" | "a:tr" | "table:table" => s.push('\n'),
                _ => {}
            }
        }
        Bit::Text(t) if inside > 0 => plain(t, &mut s),
        Bit::Text(_) => {}
    });
    s
}

/// The strings that the cells of a sheet point to.
fn strings(x: &str) -> Vec<String> {
    let (mut v, mut one, mut inside) = (vec![], String::new(), false);
    walk(x, |b| match b {
        Bit::Open("t", _) => inside = true,
        Bit::Close("t") => inside = false,
        Bit::Close("si") => v.push(std::mem::take(&mut one)),
        Bit::Text(t) if inside => plain(t, &mut one),
        _ => {}
    });
    v
}

/// `left`: so much more is taken. A string can be pointed to again and again.
fn sheet(x: &str, shared: &[String], left: &mut usize) -> String {
    let (mut s, mut value, mut inside, mut points) = (String::new(), String::new(), false, false);
    walk(x, |b| match b {
        _ if *left == 0 => {}
        Bit::Open("c", with) => points = with.contains("t=\"s\""),
        Bit::Open("v" | "t", _) => inside = true,
        Bit::Close("v" | "t") => inside = false,
        Bit::Text(t) if inside => plain(t, &mut value),
        Bit::Close("c") => {
            let v = std::mem::take(&mut value);
            let v = if points { v.trim().parse().ok().and_then(|n: usize| shared.get(n)).map_or("", String::as_str) } else { &v };
            *left = left.saturating_sub(v.len() + 1);
            s.push_str(v);
            s.push_str(" | ");
        }
        Bit::Close("row") => s.push('\n'),
        _ => {}
    });
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip file with these in it, every other one packed.
    fn zip(files: &[(&str, &str)]) -> Vec<u8> {
        let (mut b, mut list) = (vec![], vec![]);
        for (i, (name, text)) in files.iter().enumerate() {
            let data = if i % 2 == 0 {
                let mut e = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::default());
                e.write_all(text.as_bytes()).unwrap();
                e.finish().unwrap()
            } else {
                text.as_bytes().to_vec()
            };
            let how = if i % 2 == 0 { 8_u16 } else { 0 };
            let (size, long, at) = (data.len() as u32, name.len() as u16, b.len() as u32);
            let mut head = vec![20, 0, 0, 0];
            head.extend(how.to_le_bytes());
            head.extend([0; 8]);
            head.extend(size.to_le_bytes());
            head.extend((text.len() as u32).to_le_bytes());
            head.extend(long.to_le_bytes());
            head.extend([0, 0]);
            b.extend(b"PK\x03\x04");
            b.extend(&head);
            b.extend(name.as_bytes());
            b.extend(data);
            list.extend(b"PK\x01\x02\x14\x00");
            list.extend(&head);
            list.extend([0; 10]);
            list.extend(at.to_le_bytes());
            list.extend(name.as_bytes());
        }
        let at = b.len() as u32;
        b.extend(&list);
        b.extend(b"PK\x05\x06\0\0\0\0");
        b.extend((files.len() as u16).to_le_bytes());
        b.extend((files.len() as u16).to_le_bytes());
        b.extend((list.len() as u32).to_le_bytes());
        b.extend(at.to_le_bytes());
        b.extend([0, 0]);
        b
    }

    #[test]
    fn what_offices_write() {
        let word = r#"<?xml version="1.0"?><w:document><w:body><w:p><w:r><w:t>Avtal &amp; villkor</w:t></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:p><w:t>Vad</w:t></w:p></w:tc><w:tc><w:p><w:t xml:space="preserve">Pris</w:t></w:p></w:tc></w:tr></w:tbl>
            <w:p><w:instrText>PAGE</w:instrText><w:t>R&#228;ks</w:t><w:t>m&#xF6;rg&#xe5;s</w:t><w:br/><w:t>&nbsp;&</w:t></w:p></w:body></w:document>"#;
        let file = zip(&[("[Content_Types].xml", "<a/>"), ("word/document.xml", word)]);
        assert_eq!(words(&file).unwrap(), "Avtal & villkor\nVad | Pris\nRäksmörgås\n&nbsp;&");

        let free = "<office:text><text:h>Ett</text:h><text:p>två<text:s/>tre<text:line-break/>fyra <text:span>fem</text:span></text:p></office:text>";
        assert_eq!(words(&zip(&[("content.xml", free)])).unwrap(), "Ett\ntvå tre\nfyra fem");

        let shared = "<sst><si><t>Namn</t></si><si><r><t>Räk</t></r><r><t>macka</t></r></si></sst>";
        let one = r#"<row><c r="A1" t="s"><v>0</v></c><c r="B1"/></row><row><c t="s"><v>1</v></c><c><f>1+2</f><v>3</v></c><c t="s"><v>99</v></c></row>"#;
        let ten = r#"<row><c t="inlineStr"><is><t>sist</t></is></c></row>"#;
        let book = [("xl/worksheets/sheet10.xml", ten), ("xl/worksheets/sheet2.xml", one), ("xl/sharedStrings.xml", shared)];
        assert_eq!(words(&zip(&book)).unwrap(), "Namn\nRäkmacka | 3\n\nsist");

        let slide = |s: &str| format!("<p:sp><a:p><a:r><a:t>{s}</a:t></a:r></a:p></p:sp>");
        let show = zip(&[("ppt/slides/slide10.xml", &slide("tio")), ("ppt/slides/slide9.xml", &slide("nio"))]);
        assert_eq!(words(&show).unwrap(), "nio\n\ntio");
    }

    #[test]
    fn what_is_broken() {
        let whole = zip(&[("word/document.xml", "<w:p><w:t>Hej</w:t></w:p>"), ("b", "c")]);
        for n in 0..whole.len() {
            words(&whole[..n]);
            for x in [0, 1, 0x7f, 0xff] {
                let mut b = whole.clone();
                b[n] = x;
                words(&b);
            }
        }
        for s in ["<", "<w:p", "&", "&#;", "&#x110000;", "</>", "<//>", "< a>", "<w:t>å&åäöåäöåäö;"] {
            running(s, &["w:t"]);
        }
        assert_eq!(words(b"\x7fELF\0\0"), None);
        assert_eq!(words(b"PK\x03\x04 and nothing"), None);
        assert_eq!(words(b"%PDF-1.7 and nothing"), None);
        assert_eq!(words(b"sm\xf6r;9,50\r\n\r\n\r\n\r\nbr\xf6d;30\r\n").unwrap(), "smör;9,50\n\nbröd;30");
    }

    #[test]
    fn a_pdf() {
        let text = b"BT /F 12 Tf 60 780 Td 18 TL (Att betala: 412 kr) Tj T* (senast 30 december, \xe5ret ut) Tj ET";
        let mut doc = lopdf::Document::with_version("1.4");
        let pages = doc.new_object_id();
        let font = doc.add_object(lopdf::dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding"
        });
        let content = doc.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), text.to_vec()));
        let page = doc.add_object(lopdf::dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => content,
            "Resources" => lopdf::dictionary! { "Font" => lopdf::dictionary! { "F" => font } }
        });
        let all = lopdf::dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 };
        doc.objects.insert(pages, lopdf::Object::Dictionary(all));
        let root = doc.add_object(lopdf::dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", root);
        let mut file = vec![];
        doc.save_to(&mut file).unwrap();
        assert_eq!(words(&file).unwrap(), "Att betala: 412 kr\nsenast 30 december, året ut");
    }

    #[test]
    fn names() {
        for (name, mime, yes) in
            [("A.PDF", "", true), ("faktura", "application/pdf", true), ("a.docx", "", true), ("a.exe", "", false), ("pdf", "", false)]
        {
            assert_eq!(readable(name, mime), yes, "{name}");
        }
    }
}
