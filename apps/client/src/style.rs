//! Tron look for iced, built from `theme/tron.json` (via sa-shaders).

use iced::widget::{button, container, pick_list, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug)]
pub struct Colors {
    pub bg: Color,
    pub panel: Color,
    pub cyan: Color,
    pub magenta: Color,
    pub amber: Color,
    pub lime: Color,
    pub text: Color,
    pub muted: Color,
    pub grid_major: Color,
    pub grid_minor: Color,
}

fn hex(h: &str, fallback: Color) -> Color {
    sa_shaders::parse_hex(h)
        .map(|[r, g, b]| Color::from_rgb8(r, g, b))
        .unwrap_or(fallback)
}

/// Theme colors, parsed once.
pub fn colors() -> &'static Colors {
    static C: OnceLock<Colors> = OnceLock::new();
    C.get_or_init(|| {
        let t = sa_shaders::theme();
        let acc = |k: &str, f: Color| t.accents.get(k).map(|h| hex(h, f)).unwrap_or(f);
        let bg = hex(&t.background, Color::BLACK);
        Colors {
            bg,
            panel: hex(&t.fog.color, bg),
            cyan: acc("cyan", Color::from_rgb(0.1, 0.9, 1.0)),
            magenta: acc("magenta", Color::from_rgb(1.0, 0.2, 0.7)),
            amber: acc("amber", Color::from_rgb(1.0, 0.7, 0.0)),
            lime: acc("lime", Color::from_rgb(0.5, 1.0, 0.3)),
            text: hex(&t.text.primary, Color::WHITE),
            muted: hex(&t.text.muted, Color::from_rgb(0.4, 0.5, 0.6)),
            grid_major: hex(&t.grid.major, Color::from_rgb(0.1, 0.9, 1.0)),
            grid_minor: hex(&t.grid.minor, Color::from_rgb(0.0, 0.4, 0.5)),
        }
    })
}

pub fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

pub fn theme() -> Theme {
    let c = colors();
    Theme::custom(
        crate::APP_NAME,
        iced::theme::Palette {
            background: c.bg,
            text: c.text,
            primary: c.cyan,
            success: c.lime,
            warning: c.amber,
            danger: c.magenta,
        },
    )
}

/// Top and status bars.
pub fn bar(_: &Theme) -> container::Style {
    let c = colors();
    container::Style {
        text_color: Some(c.text),
        background: Some(Background::Color(c.panel)),
        border: Border {
            color: alpha(c.cyan, 0.35),
            width: 1.0,
            radius: 0.0.into(),
        },
        shadow: Shadow {
            color: alpha(c.cyan, 0.25),
            offset: Vector::ZERO,
            blur_radius: 10.0,
        },
        ..container::Style::default()
    }
}

/// A view pane: dark body with a glowing neon edge (brighter when focused).
pub fn pane(focused: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let c = colors();
        let edge = if focused { c.cyan } else { alpha(c.cyan, 0.45) };
        container::Style {
            text_color: Some(c.text),
            background: Some(Background::Color(c.bg)),
            border: Border {
                color: edge,
                width: 1.0,
                radius: 3.0.into(),
            },
            shadow: Shadow {
                color: alpha(c.cyan, if focused { 0.55 } else { 0.18 }),
                offset: Vector::ZERO,
                blur_radius: if focused { 16.0 } else { 8.0 },
            },
            ..container::Style::default()
        }
    }
}

pub fn title_bar(focused: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let c = colors();
        container::Style {
            text_color: Some(if focused { c.cyan } else { c.muted }),
            background: Some(Background::Color(alpha(c.panel, 0.95))),
            border: Border {
                color: alpha(c.cyan, if focused { 0.8 } else { 0.3 }),
                width: 1.0,
                radius: 3.0.into(),
            },
            ..container::Style::default()
        }
    }
}

pub fn neon_button(accent: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let c = colors();
        let (bg, glow) = match status {
            button::Status::Hovered => (alpha(accent, 0.18), 0.6),
            button::Status::Pressed => (alpha(accent, 0.35), 0.8),
            button::Status::Disabled => (Color::TRANSPARENT, 0.0),
            button::Status::Active => (alpha(accent, 0.06), 0.3),
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if matches!(status, button::Status::Disabled) {
                c.muted
            } else {
                accent
            },
            border: Border {
                color: alpha(accent, 0.8),
                width: 1.0,
                radius: 2.0.into(),
            },
            shadow: Shadow {
                color: alpha(accent, glow),
                offset: Vector::ZERO,
                blur_radius: 8.0,
            },
            snap: true,
        }
    }
}

/// Borderless glyph button for pane title bars.
pub fn ghost_button(_: &Theme, status: button::Status) -> button::Style {
    let c = colors();
    button::Style {
        background: None,
        text_color: if matches!(status, button::Status::Hovered) {
            c.magenta
        } else {
            c.muted
        },
        border: Border::default(),
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn pick(_: &Theme, status: pick_list::Status) -> pick_list::Style {
    let c = colors();
    let hot = !matches!(status, pick_list::Status::Active);
    pick_list::Style {
        text_color: c.text,
        placeholder_color: c.muted,
        handle_color: c.cyan,
        background: Background::Color(c.bg),
        border: Border {
            color: alpha(c.cyan, if hot { 0.9 } else { 0.45 }),
            width: 1.0,
            radius: 2.0.into(),
        },
    }
}

pub fn input(_: &Theme, status: text_input::Status) -> text_input::Style {
    let c = colors();
    let hot = matches!(
        status,
        text_input::Status::Focused { .. } | text_input::Status::Hovered
    );
    text_input::Style {
        background: Background::Color(c.bg),
        border: Border {
            color: alpha(c.cyan, if hot { 0.95 } else { 0.45 }),
            width: 1.0,
            radius: 2.0.into(),
        },
        icon: c.cyan,
        placeholder: c.muted,
        value: c.text,
        selection: alpha(c.magenta, 0.4),
    }
}
