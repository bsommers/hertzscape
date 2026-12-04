//! Keyboard map (contracts/surfaces.md, Keyboard column).

use crate::model::ViewKind;
use iced::keyboard::{Key, Modifiers, key::Named};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    TogglePause,
    AddView(ViewKind),
    RemoveView,
    FftSmaller,
    FftLarger,
    CycleWindow,
    CyclePalette,
    CycleAveraging,
    Snapshot,
    OpenSource,
    Seek(f64),
    /// `z` / `Z`: zoom FFT in (halve span, first press centres on the strongest peak) / out.
    ZoomIn,
    ZoomOut,
    /// `r`: start/stop raw recording of the current source.
    ToggleRecord,
}

/// Seek step for `←` / `→` (seconds).
pub const SEEK_STEP_S: f64 = 5.0;

/// Map a key press to an action. Keys with Ctrl/Alt/Super are left to the platform.
pub fn action_for(key: &Key, mods: Modifiers) -> Option<Action> {
    if mods.control() || mods.alt() || mods.logo() {
        return None;
    }
    match key.as_ref() {
        Key::Named(Named::Space) => Some(Action::TogglePause),
        Key::Named(Named::ArrowLeft) => Some(Action::Seek(-SEEK_STEP_S)),
        Key::Named(Named::ArrowRight) => Some(Action::Seek(SEEK_STEP_S)),
        Key::Character(c) => {
            let mut chars = c.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            if let Some(d) = ch.to_digit(10) {
                return ViewKind::from_digit(d).map(Action::AddView);
            }
            match ch {
                'z' => return Some(Action::ZoomIn),
                'Z' => return Some(Action::ZoomOut),
                _ => {}
            }
            match ch.to_ascii_lowercase() {
                ' ' => Some(Action::TogglePause),
                'm' => Some(Action::AddView(ViewKind::Mesh3d)),
                'x' => Some(Action::RemoveView),
                '[' => Some(Action::FftSmaller),
                ']' => Some(Action::FftLarger),
                'w' => Some(Action::CycleWindow),
                'p' => Some(Action::CyclePalette),
                'a' => Some(Action::CycleAveraging),
                's' => Some(Action::Snapshot),
                'o' => Some(Action::OpenSource),
                'r' => Some(Action::ToggleRecord),
                _ => None,
            }
        }
        _ => None,
    }
}

/// One-line help shown in the status bar.
pub const HELP: &str = "SPACE pause · 1-7 view · m mesh · x close · [ ] fft · w win · z/Z zoom · p pal · s snap · r rec · o open";

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(s: &str) -> Option<Action> {
        action_for(&Key::Character(s.into()), Modifiers::empty())
    }

    #[test]
    fn c01_keymap_matches_surfaces_contract() {
        assert_eq!(
            action_for(&Key::Named(Named::Space), Modifiers::empty()),
            Some(Action::TogglePause)
        );
        for (d, k) in ViewKind::ALL.iter().enumerate() {
            assert_eq!(ch(&(d + 1).to_string()), Some(Action::AddView(*k)));
        }
        assert_eq!(ch("8"), None);
        assert_eq!(ch("0"), None);
        assert_eq!(ch("m"), Some(Action::AddView(ViewKind::Mesh3d)));
        assert_eq!(ch("x"), Some(Action::RemoveView));
        assert_eq!(ch("["), Some(Action::FftSmaller));
        assert_eq!(ch("]"), Some(Action::FftLarger));
        assert_eq!(ch("w"), Some(Action::CycleWindow));
        assert_eq!(ch("W"), Some(Action::CycleWindow));
        assert_eq!(ch("s"), Some(Action::Snapshot));
        assert_eq!(ch("o"), Some(Action::OpenSource));
        // cap:record
        assert_eq!(ch("r"), Some(Action::ToggleRecord));
        // cap:zoom (T14)
        assert_eq!(ch("z"), Some(Action::ZoomIn));
        assert_eq!(ch("Z"), Some(Action::ZoomOut));
        assert_eq!(
            action_for(&Key::Named(Named::ArrowLeft), Modifiers::empty()),
            Some(Action::Seek(-SEEK_STEP_S))
        );
        assert_eq!(
            action_for(&Key::Named(Named::ArrowRight), Modifiers::empty()),
            Some(Action::Seek(SEEK_STEP_S))
        );
    }

    #[test]
    fn c01_keymap_ignores_modifiers_and_unknown_keys() {
        assert_eq!(
            action_for(&Key::Character("s".into()), Modifiers::CTRL),
            None
        );
        assert_eq!(
            action_for(&Key::Character("1".into()), Modifiers::ALT),
            None
        );
        assert_eq!(ch("q"), None);
        assert_eq!(ch("ab"), None);
        assert_eq!(
            action_for(&Key::Named(Named::Escape), Modifiers::empty()),
            None
        );
        // Shift is fine (e.g. `]` needs it on some layouts).
        assert_eq!(
            action_for(&Key::Character("]".into()), Modifiers::SHIFT),
            Some(Action::FftLarger)
        );
    }
}
