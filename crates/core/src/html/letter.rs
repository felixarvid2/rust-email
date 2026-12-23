//! A page that goes on in another letter: what is answered, or sent on. It is
//! made anew of what Kuvert has understood, so that nothing hidden, no scripts
//! and no trackers go along.

use std::fmt::Write as _;
use std::sync::Arc;

use super::{Block, Cell, Kind, MAX_QUOTE, Page, Row, Source, Span, escaped};
use crate::links;

/// Rather only the words than a letter that is as large as this.
const MOST: usize = 1_000_000;

impl Page {
    /// `picture`: where that one is found by who reads it, if it is to be seen.
    /// None if it is too much.
    pub fn for_letter(&self, picture: impl Fn(&Source) -> Option<String>) -> Option<String> {
        let mut out = String::new();
        let (mut deep, mut table): (u8, Option<Arc<[u16]>>) = (0, None);
        for (i, b) in self.blocks.iter().enumerate() {
            if out.len() > MOST {
                return None;
            }
            let row = if let Block::Text { kind: Kind::Row(r), .. } = b { Some(r) } else { None };
            let to = if let Block::Text { quote, .. } = b { (*quote).min(MAX_QUOTE) } else { deep };
            let mut same = to == deep && matches!((&table, row), (Some(t), Some(r)) if Arc::ptr_eq(t, &r.widths));
            // A picture that belongs to the next row is in the table too
            let between = matches!(b, Block::Image { .. })
                && self.blocks[i..].iter().find(|b| !matches!(b, Block::Image { .. })).is_some_and(|n| {
                    matches!((&table, n), (Some(t), Block::Text { kind: Kind::Row(r), quote, .. }) if Arc::ptr_eq(t, &r.widths) && *quote == deep)
                });
            same |= between;
            if !same && table.take().is_some() {
                out.push_str("</table>");
            }
            for _ in deep..to {
                out.push_str("<blockquote type=\"cite\" style=\"margin:0 0 12px;border-left:2px solid #c0c0c0;padding-left:12px\">");
            }
            for _ in to..deep {
                out.push_str("</blockquote>");
            }
            deep = to;
            match b {
                Block::Rule => out.push_str("<hr style=\"border:0;border-top:1px solid #ccc\">"),
                Block::Image { source, alt, link, width } => {
                    let seen = match picture(source) {
                        Some(src) => {
                            let wide = width.map(|w| format!(" width=\"{}\"", w.round())).unwrap_or_default();
                            format!("<img src=\"{}\"{wide} alt=\"{}\" style=\"max-width:100%\">", escaped(&src), escaped(alt))
                        }
                        None if alt.trim().is_empty() => continue,
                        None => format!("[{}]", escaped(alt)),
                    };
                    let link = link.as_deref().and_then(address);
                    let (a, end) = link.map_or_else(Default::default, |l| (format!("<a href=\"{}\">", escaped(&l)), "</a>"));
                    let _ = match &table {
                        Some(t) => write!(out, "<tr><td colspan=\"{}\" style=\"padding-top:6px\">{a}{seen}{end}</td></tr>", t.len()),
                        None => write!(out, "<p style=\"margin:0 0 12px\">{a}{seen}{end}</p>"),
                    };
                }
                Block::Text { spans, kind, .. } => match kind {
                    Kind::Row(r) => {
                        if !same {
                            out.push_str("<table cellpadding=\"0\" cellspacing=\"0\" style=\"border-collapse:collapse;margin:0 0 12px\">");
                            table = Some(r.widths.clone());
                        }
                        write_row(&mut out, r, spans);
                    }
                    Kind::Text => around(&mut out, "<p style=\"margin:0 0 12px\">", spans, "</p>"),
                    Kind::Button => {
                        let style =
                            "display:inline-block;background:#35566b;color:#fff;padding:8px 16px;border-radius:8px;text-decoration:none";
                        out.push_str("<p style=\"margin:0 0 12px\">");
                        words(&mut out, spans, style);
                        out.push_str("</p>");
                    }
                    Kind::Heading(n) => {
                        let (n, size) = ((*n).clamp(1, 3), [22, 18, 16][usize::from((*n).clamp(1, 3)) - 1]);
                        around(&mut out, &format!("<h{n} style=\"margin:0 0 8px;font-size:{size}px\">"), spans, &format!("</h{n}>"));
                    }
                    Kind::Pre => {
                        out.push_str("<pre style=\"white-space:pre-wrap;margin:0 0 12px\">");
                        spans.iter().for_each(|s| out.push_str(&escaped(&s.text)));
                        out.push_str("</pre>");
                    }
                    // "a)", which no list has by itself
                    Kind::Item(mark, depth) if mark != "•" && mark.strip_suffix('.').is_none_or(|n| n.parse::<u32>().is_err()) => {
                        let from = format!("<p style=\"margin:0 0 4px {}px\">{} ", 40 * (u32::from((*depth).min(12)) + 1), escaped(mark));
                        around(&mut out, &from, spans, "</p>");
                    }
                    Kind::Item(mark, depth) => {
                        let number = mark.strip_suffix('.').and_then(|n| n.parse::<u32>().ok());
                        let list = number.map_or("ul".to_string(), |n| format!("ol start=\"{n}\""));
                        let more = usize::from((*depth).min(12));
                        out.push_str(&"<ul style=\"margin:0;list-style:none\">".repeat(more));
                        around(&mut out, &format!("<{list} style=\"margin:0 0 4px\"><li>"), spans, &format!("</li></{}>", &list[..2]));
                        out.push_str(&"</ul>".repeat(more));
                    }
                },
            }
        }
        if table.is_some() {
            out.push_str("</table>");
        }
        out.push_str(&"</blockquote>".repeat(usize::from(deep)));
        Some(out)
    }
}

/// Only what may be opened from here too, and without what follows the reader.
fn address(link: &str) -> Option<String> {
    links::allowed(link).map(|u| links::without_tracking(&u).to_string())
}

fn write_row(out: &mut String, r: &Row, spans: &[Span]) {
    out.push_str("<tr>");
    let empty = |out: &mut String, n: usize| {
        if n > 0 {
            let _ = write!(out, "<td colspan=\"{n}\" style=\"border-bottom:1px solid #ddd\"></td>");
        }
    };
    let mut at = 0;
    for Cell { spans: within, columns, right } in &r.cells {
        empty(out, columns.start.saturating_sub(at));
        let side = if *right { "right" } else { "left" };
        let style = format!("padding:6px 20px 6px 0;vertical-align:top;border-bottom:1px solid #ddd;text-align:{side}");
        let _ = write!(out, "<td colspan=\"{}\" align=\"{side}\" style=\"{style}\">", columns.len());
        words(out, spans.get(within.clone()).unwrap_or_default(), "");
        out.push_str("</td>");
        at = columns.end;
    }
    empty(out, r.widths.len().saturating_sub(at));
    out.push_str("</tr>");
}

fn around(out: &mut String, from: &str, spans: &[Span], to: &str) {
    out.push_str(from);
    words(out, spans, "");
    out.push_str(to);
}

fn words(out: &mut String, spans: &[Span], links: &str) {
    let mut open: Option<&str> = None;
    for s in spans {
        if s.link.as_deref() != open {
            if open.take().is_some_and(|l| address(l).is_some()) {
                out.push_str("</a>");
            }
            open = s.link.as_deref();
            if let Some(to) = open.and_then(address) {
                let style = if links.is_empty() { String::new() } else { format!(" style=\"{links}\"") };
                let _ = write!(out, "<a href=\"{}\"{style}>", escaped(&to));
            }
        }
        let marks = [(s.bold, "b"), (s.italic, "i"), (s.strike, "s"), (s.code, "code")];
        for (_, m) in marks.iter().filter(|m| m.0) {
            let _ = write!(out, "<{m}>");
        }
        out.push_str(&escaped(&s.text).replace("  ", "&nbsp; ").replace('\n', "<br>"));
        for (_, m) in marks.iter().rev().filter(|m| m.0) {
            let _ = write!(out, "</{m}>");
        }
    }
    if open.is_some_and(|l| address(l).is_some()) {
        out.push_str("</a>");
    }
}

#[cfg(test)]
mod tests {
    use super::super::from_html;
    use super::*;

    #[test]
    fn goes_on_as_it_was() {
        let html = "<h1>Order</h1><script>x</script><p style='display:none'>dold</p><p>Hej <b>Sam</b> &amp; <a href='https://a.example/x?id=1&utm_source=y'>läs <i>mer</i></a> <a href='javascript:x()'>nej</a></p>
            <table><tr><th>Vara</th><th align=right>Pris</th></tr><tr><td>Kaffe &lt;mörk&gt;<br>500 g</td><td align=right>45 kr</td></tr><tr><td colspan=2 align=right>Allt: 45 kr</td></tr></table>
            <a href='https://a.example/b' style='background:#05f;padding:8px'>Följ</a><ul><li>ett<ol start=3><li>tre</li></ol></li></ul><pre>a  b\n c</pre>
            <img src='cid:a' alt='Ett &quot;hus' width=200><img src='https://t.example/o.gif' width=1 height=1><blockquote>Då<blockquote>Förr</blockquote></blockquote><hr>";
        let page = from_html(html);
        let out = page.for_letter(|s| matches!(s, Source::Cid(_)).then(|| "cid:p0@kuvert".into())).unwrap();
        let again = from_html(&out);
        assert_eq!(again.words(false, true), page.words(false, true), "{out}");
        assert_eq!(out.matches("<table").count(), 1);
        assert!(
            out.contains("href=\"https://a.example/x?id=1\"") && out.contains("src=\"cid:p0@kuvert\" width=\"200\" alt=\"Ett &quot;hus\""),
            "{out}"
        );
        for bad in ["script", "dold", "t.example", "utm_"] {
            assert!(!out.contains(bad), "{bad}: {out}");
        }
        let kinds = |p: &Page| p.blocks.iter().filter(|b| matches!(b, Block::Text { kind: Kind::Row(_) | Kind::Button, .. })).count();
        assert_eq!((kinds(&page), kinds(&again)), (3, 3), "{again:?}");
        // Pictures of what the rows are about do not divide the table
        let html = "<table><tr><td>Vara</td><td>Pris</td></tr><tr><td><img src='https://a.example/1.jpg' width=64>Kaffe</td><td>45 kr</td></tr></table><img src='https://a.example/2.jpg'>";
        let out = from_html(html).for_letter(|_| Some("https://a.example/1.jpg".into())).unwrap();
        assert_eq!((out.matches("<table").count(), out.matches("<img").count(), out.matches("<p").count()), (1, 2, 1), "{out}");
        assert!(!page.for_letter(|_| None).unwrap().contains("<img"));
        assert!(from_html(&"<p>å</p>".repeat(3)).for_letter(|_| None).is_some());
    }
}
