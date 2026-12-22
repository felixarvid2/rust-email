//! Drawn things: the signs of the interface and the faces of people.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use cosmic::Element;
use cosmic::iced::Color;
use cosmic::widget::{container, text};

use crate::style::{Look, mix, rgb};

/// A sign of the interface, in the colour of the text around it.
pub fn icon(name: &'static str, size: u16) -> cosmic::widget::icon::Icon {
    static MADE: LazyLock<Mutex<HashMap<&'static str, cosmic::widget::icon::Handle>>> = LazyLock::new(Mutex::default);
    let mut made = MADE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(h) = made.get(name) {
        return cosmic::widget::icon::icon(h.clone()).size(size);
    }
    let Some(svg) = crate::icons::svg(name) else {
        return cosmic::widget::icon::from_name(name).size(size).icon();
    };
    let h = cosmic::widget::icon::from_svg_bytes(svg.into_bytes()).symbolic(true);
    made.insert(name, h.clone());
    cosmic::widget::icon::icon(h).size(size)
}

/// Those that accounts and faces have. All can carry white letters.
pub const COLORS: [[u8; 3]; 10] = [
    [0x2F, 0x7F, 0xD8],
    [0xD8, 0x5A, 0x3A],
    [0x2E, 0x96, 0x6B],
    [0x8A, 0x5B, 0xD6],
    [0xC9, 0x4B, 0x8C],
    [0xB9, 0x7A, 0x14],
    [0x1E, 0x90, 0xA8],
    [0x6C, 0x78, 0x8C],
    [0x5E, 0x6A, 0xD2],
    [0x7B, 0x8F, 0x2A],
];

pub fn account_color(n: usize) -> Color {
    rgb(COLORS[n % COLORS.len()])
}

/// The first letters of the first and the last word.
pub fn initials(name: &str) -> String {
    let words: Vec<char> = name
        .split(|c: char| c.is_whitespace() || c == '@' || c == '.' || c == '-' || c == '_')
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .collect();
    let first = words.first().copied();
    let last = if name.contains('@') { None } else { words.last().copied().filter(|_| words.len() > 1) };
    first.into_iter().chain(last).flat_map(char::to_uppercase).collect()
}

/// The same person always gets the same colour: by the address, as the name
/// is whatever the sender says.
fn color_of(email: &str) -> Color {
    // FNV-1a, which also tells short and similar addresses apart
    let n = email.to_lowercase().bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    rgb(COLORS[(n ^ (n >> 15)) as usize % COLORS.len()])
}

/// A round picture of somebody: their letters on their colour. Pictures from
/// the network would tell who the user writes to.
pub fn face<'a, M: 'a>(look: Look, name: &str, email: &str, size: f32) -> Element<'a, M> {
    let c = color_of(email);
    let shown = initials(if name.is_empty() { email } else { name });
    let letters = text::body(shown).size(size * 0.38).font(cosmic::font::semibold()).class(crate::style::color(Color::WHITE));
    container(letters).center(size).class(look.shaded(mix(c, Color::WHITE, 0.16), mix(c, Color::BLACK, 0.10), size / 2.0)).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_of_people() {
        for (name, l) in
            [("Anna Berg", "AB"), ("anna", "A"), ("Åsa Maria af Öberg", "ÅÖ"), ("x.y@example.com", "X"), ("", ""), ("(!) Ok", "O")]
        {
            assert_eq!(initials(name), l);
        }
        assert_eq!(color_of("A@b.se"), color_of("a@B.se"));
    }
}
