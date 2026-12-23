//! The colours and shapes, all from the desktop's theme: accent colour, light
//! or dark, and how round the user wants things. Mostly the same as in Hylla,
//! the file manager of the same desktop, so that they look like one family.

use cosmic::Element;
use cosmic::iced::advanced::text::{Ellipsize, EllipsizeHeightLimit, Wrapping};
use cosmic::iced::border::Radius;
use cosmic::iced::{Background, Border, Color, Length, Shadow, Vector, gradient};
use cosmic::widget::{self, button, container, text};

use crate::art;

#[derive(Debug, Clone, Copy)]
pub struct Look {
    pub dark: bool,
    pub accent: Color,
    /// Readable as text, which the accent itself is not always.
    pub accent_text: Color,
    pub on_accent: Color,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    /// Cards that letters lie on.
    pub card: Color,
    pub hover: Color,
    pub press: Color,
    pub line: Color,
    pub danger: Color,
    pub warn: Color,
    pub good: Color,
    /// Small, normal and large corners.
    pub s: f32,
    pub m: f32,
    pub l: f32,
}

pub fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let f = |a: f32, b: f32| a + (b - a) * t;
    Color { r: f(a.r, b.r), g: f(a.g, b.g), b: f(a.b, b.b), a: f(a.a, b.a) }
}

pub fn rgb([r, g, b]: [u8; 3]) -> Color {
    Color::from_rgb8(r, g, b)
}

pub type Class = cosmic::theme::Container<'static>;

impl Look {
    pub fn now() -> Self {
        let theme = cosmic::theme::active();
        let t = theme.cosmic();
        let text: Color = t.on_primary_container_color().into();
        let card: Color = t.primary_container_color().into();
        Self {
            dark: t.is_dark,
            accent: t.accent_color().into(),
            accent_text: t.accent_text_color().into(),
            on_accent: t.on_accent_color().into(),
            text,
            dim: alpha(text, 0.66),
            faint: alpha(text, 0.42),
            card,
            hover: alpha(text, 0.065),
            press: alpha(text, 0.12),
            line: alpha(text, 0.10),
            danger: t.destructive_text_color().into(),
            warn: t.warning_text_color().into(),
            good: t.success_text_color().into(),
            s: t.corner_radii.radius_xs[0].max(2.0) + 2.0,
            m: t.corner_radii.radius_s[0] + 2.0,
            l: t.corner_radii.radius_m[0],
        }
    }

    /// The same colour to look at, on a card, but not see-through.
    pub fn solid(self, c: Color) -> Color {
        mix(self.card, Color { a: 1.0, ..c }, c.a)
    }

    /// A surface with a colour and corners.
    pub fn plate(self, color: Color, radius: impl Into<Radius>) -> Class {
        self.framed(color, radius, Color::TRANSPARENT, 0.0)
    }

    pub fn framed(self, color: Color, radius: impl Into<Radius>, line: Color, width: f32) -> Class {
        let (radius, text) = (radius.into(), self.text);
        Class::custom(move |_| container::Style {
            text_color: Some(text),
            icon_color: Some(text),
            background: Some(Background::Color(color)),
            border: Border { color: line, width, radius },
            ..container::Style::default()
        })
    }

    /// Behind what can be chosen on a card: lighter than it, in both modes.
    pub fn raised(self) -> [Color; 3] {
        if self.dark {
            [alpha(self.text, 0.04), alpha(self.text, 0.075), alpha(self.text, 0.12)]
        } else {
            [alpha(Color::WHITE, 0.62), alpha(Color::WHITE, 0.95), alpha(self.text, 0.09)]
        }
    }

    /// Something floating above the rest: menus, dialogs, the palette.
    pub fn floating(self, radius: f32) -> Class {
        let (color, line, text) = (self.float_color(), self.line, self.text);
        let shadow = if self.dark { 0.55 } else { 0.22 };
        Class::custom(move |_| container::Style {
            text_color: Some(text),
            icon_color: Some(text),
            background: Some(Background::Color(color)),
            border: Border { color: line, width: 1.0, radius: radius.into() },
            shadow: Shadow { color: Color { a: shadow, ..Color::BLACK }, offset: Vector::new(0.0, 10.0), blur_radius: 36.0 },
            snap: true,
        })
    }

    pub fn float_color(self) -> Color {
        if self.dark { mix(self.card, Color::WHITE, 0.045) } else { mix(self.card, Color::WHITE, 0.7) }
    }

    /// From one colour to another, down and to the right.
    pub fn shaded(self, from: Color, to: Color, radius: f32) -> Class {
        let g = gradient::Linear::new(cosmic::iced::Radians(2.4)).add_stop(0.0, from).add_stop(1.0, to);
        Class::custom(move |_| container::Style {
            background: Some(Background::Gradient(g.into())),
            border: Border { radius: radius.into(), ..Border::default() },
            ..container::Style::default()
        })
    }

    /// A button with only a colour behind it: `on` when it is what is shown.
    pub fn flat(self, on: bool, radius: f32) -> cosmic::theme::Button {
        let rest = if on { alpha(self.accent, if self.dark { 0.20 } else { 0.16 }) } else { Color::TRANSPARENT };
        let over = if on { alpha(self.accent, 0.28) } else { self.hover };
        let down = if on { alpha(self.accent, 0.34) } else { self.press };
        self.colored(rest, over, down, if on { self.accent_text } else { self.text }, radius)
    }

    /// A line in a list, that the keys may be at.
    pub fn row(self, at: bool) -> cosmic::theme::Button {
        if at { self.colored(self.hover, self.hover, self.press, self.text, self.m) } else { self.flat(false, self.m) }
    }

    pub fn colored(self, rest: Color, over: Color, down: Color, ink: Color, radius: f32) -> cosmic::theme::Button {
        let accent = self.accent;
        let look = self;
        let style = move |color: Color, ink: Color, focused: bool| button::Style {
            background: Some(Background::Color(color)),
            border_radius: radius.into(),
            icon_color: Some(look.solid(ink)),
            text_color: Some(ink),
            outline_width: if focused { 1.5 } else { 0.0 },
            outline_color: if focused { accent } else { Color::TRANSPARENT },
            ..button::Style::new()
        };
        cosmic::theme::Button::Custom {
            active: Box::new(move |focused, _| style(rest, ink, focused)),
            disabled: Box::new(move |_| style(rest, alpha(ink, 0.32), false)),
            hovered: Box::new(move |focused, _| style(over, ink, focused)),
            pressed: Box::new(move |focused, _| style(down, ink, focused)),
        }
    }
}

/// A square button with an icon, and what it does (and its keys) as a tip.
pub fn icon_button<'a, M: Clone + 'static>(look: Look, icon: &'static str, tip: String, on: bool, message: Option<M>) -> Element<'a, M> {
    let b = button::custom(art::icon(icon, 18)).padding(7).class(look.flat(on, look.m)).on_press_maybe(message);
    widget::tooltip(b, text::caption(tip), widget::tooltip::Position::Bottom).into()
}

/// Up and down, with a slim bar that keeps to the edge.
pub fn scroll<'a, M: 'a>(e: impl Into<Element<'a, M>>) -> cosmic::iced::widget::Scrollable<'a, M, cosmic::Theme, cosmic::Renderer> {
    use cosmic::iced::widget::scrollable::{Direction, Scrollbar};
    cosmic::iced::widget::scrollable(e)
        .direction(Direction::Vertical(Scrollbar::new().width(6).scroller_width(5).margin(3)))
        .class(cosmic::theme::iced::Scrollable::Minimal)
}

/// One line that ends with … where the room does.
pub fn line<'a>(s: impl Into<std::borrow::Cow<'a, str>> + 'a) -> widget::Text<'a, cosmic::Theme, cosmic::Renderer> {
    text::body(s).wrapping(Wrapping::None).ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)))
}

pub fn small<'a>(s: impl Into<std::borrow::Cow<'a, str>> + 'a) -> widget::Text<'a, cosmic::Theme, cosmic::Renderer> {
    line(s).size(12.0).line_height(cosmic::iced::Pixels(17.0))
}

pub fn gap<'a, M: 'a>(w: f32, h: f32) -> Element<'a, M> {
    widget::space().width(Length::Fixed(w)).height(Length::Fixed(h)).into()
}

pub fn fill<'a, M: 'a>() -> Element<'a, M> {
    widget::space().width(Length::Fill).into()
}

pub fn color(c: Color) -> cosmic::theme::Text {
    cosmic::theme::Text::Color(c)
}

/// An icon in a colour of its own.
pub fn tinted<'a, M: 'a>(name: &'static str, size: u16, color: Color) -> Element<'a, M> {
    // Drawn pictures pay no heed to how see-through a colour is
    let color = Look::now().solid(color);
    let class = cosmic::theme::Svg::custom(move |_| cosmic::iced::widget::svg::Style { color: Some(color) });
    art::icon(name, size).class(class).into()
}

pub fn dot<'a, M: 'a>(color: Color, size: f32) -> Element<'a, M> {
    container(gap(size, size)).class(Look::now().plate(color, size / 2.0)).into()
}

/// The most important thing to press, or something beside it.
pub fn act<'a, M: Clone + 'static>(
    look: Look,
    icon: Option<&'static str>,
    label: impl Into<std::borrow::Cow<'a, str>> + 'a,
    strong: bool,
    m: Option<M>,
) -> Element<'a, M> {
    let class = if strong {
        look.colored(look.accent, mix(look.accent, look.text, 0.15), mix(look.accent, look.text, 0.25), look.on_accent, look.m)
    } else {
        look.colored(look.hover, look.press, look.press, look.text, look.m)
    };
    let mut r = widget::row::with_capacity(2).spacing(8).align_y(cosmic::iced::alignment::Vertical::Center);
    if let Some(i) = icon {
        r = r.push(art::icon(i, 16));
    }
    r = r.push(line(label).width(Length::Shrink).font(cosmic::font::semibold()));
    button::custom(r).padding([8, 15]).class(class).on_press_maybe(m).into()
}

/// One of several, or something that is on or off.
pub fn choice<'a, M: Clone + 'static>(look: Look, label: impl Into<std::borrow::Cow<'a, str>> + 'a, on: bool, m: M) -> Element<'a, M> {
    button::custom(line(label).width(Length::Shrink)).padding([6, 13]).class(look.flat(on, look.s)).on_press(m).into()
}

pub fn quiet<'a, M: 'a>(look: Look, s: impl Into<std::borrow::Cow<'a, str>> + 'a) -> Element<'a, M> {
    text::caption(s).wrapping(Wrapping::WordOrGlyph).class(color(look.dim)).into()
}
