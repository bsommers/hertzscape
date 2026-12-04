//! Keyboard map (contracts/surfaces.md, "Keyboard" column) plus a few GPUI-only extras.

/// Panel kinds, in the order of the `1`..`7` keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewKind {
    Mesh3d,
    Spectrum,
    Waterfall,
    Strip,
    Scope,
    Constellation,
    Tunnel,
}

impl ViewKind {
    pub const ALL: [ViewKind; 7] = [
        ViewKind::Mesh3d,
        ViewKind::Spectrum,
        ViewKind::Waterfall,
        ViewKind::Strip,
        ViewKind::Scope,
        ViewKind::Constellation,
        ViewKind::Tunnel,
    ];

    pub fn title(self) -> &'static str {
        match self {
            ViewKind::Mesh3d => "MESH 3D",
            ViewKind::Spectrum => "SPECTRUM",
            ViewKind::Waterfall => "WATERFALL",
            ViewKind::Strip => "STRIP / BANDS",
            ViewKind::Scope => "SCOPE",
            ViewKind::Constellation => "CONSTELLATION",
            ViewKind::Tunnel => "TUNNEL",
        }
    }

    /// Drawn by sa-render offscreen (needs the GPU worker) rather than by GPUI paths.
    pub fn is_3d(self) -> bool {
        matches!(self, ViewKind::Mesh3d | ViewKind::Tunnel)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// `o`: open-source picker.
    OpenPicker,
    /// `[` / `]`.
    FftSmaller,
    FftLarger,
    /// `w`.
    CycleWindow,
    /// `a` (GPUI extra).
    CycleAveraging,
    /// `p` (GPUI extra).
    CyclePalette,
    /// `1`..`7`.
    AddView(ViewKind),
    /// `x`: remove the focused view.
    RemoveView,
    /// `m`: add another mesh.
    AddMesh,
    /// `space`.
    TogglePause,
    /// `←` / `→`: seek by seconds.
    Seek(i8),
    /// `s`: export PNG/JSON/CSV snapshot.
    Snapshot,
    /// `r`: toggle recording.
    ToggleRecord,
    /// `tab` / `shift-tab`: move panel focus.
    FocusNext,
    FocusPrev,
    /// `h` (GPUI extra): toggle peak hold.
    TogglePeakHold,
    /// `escape`: close the picker / overlay.
    Escape,
    /// `up` / `down` / `enter` inside the picker.
    Up,
    Down,
    Enter,
    /// `ctrl-q` / `q`.
    Quit,
    /// `z` / `shift-z`: zoom FFT in (halve span; first press centres on the strongest peak) / out.
    ZoomIn,
    ZoomOut,
}

/// Map a GPUI key name (`Keystroke::key`) plus modifiers to an action.
pub fn map_key(key: &str, shift: bool, ctrl: bool) -> Option<Action> {
    use Action::*;
    if ctrl {
        return match key {
            "q" | "w" => Some(Quit),
            _ => None,
        };
    }
    Some(match key {
        "o" => OpenPicker,
        "[" => FftSmaller,
        "]" => FftLarger,
        "w" => CycleWindow,
        "a" => CycleAveraging,
        "p" => CyclePalette,
        "1" | "2" | "3" | "4" | "5" | "6" | "7" => {
            let i = key.as_bytes()[0] - b'1';
            AddView(ViewKind::ALL[i as usize])
        }
        "x" | "delete" => RemoveView,
        "m" => AddMesh,
        "space" | " " => TogglePause,
        "left" => Seek(-1),
        "right" => Seek(1),
        "s" => Snapshot,
        "r" => ToggleRecord,
        "tab" if shift => FocusPrev,
        "tab" => FocusNext,
        "h" => TogglePeakHold,
        "escape" => Escape,
        "up" => Up,
        "down" => Down,
        "enter" => Enter,
        "q" => Quit,
        "z" | "Z" if shift => ZoomOut,
        "Z" => ZoomOut,
        "z" => ZoomIn,
        _ => return None,
    })
}

/// One-line key help for the status bar.
pub const KEY_HINTS: &str = "o open  [ ] fft  w win  a avg  p pal  1-7 view  x del  m mesh  space pause  ← → seek  s snap  r rec  z/Z zoom  q quit";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g01_keymap_matches_surfaces_contract() {
        // Every key listed in contracts/surfaces.md maps to its capability.
        assert_eq!(map_key("o", false, false), Some(Action::OpenPicker));
        assert_eq!(map_key("[", false, false), Some(Action::FftSmaller));
        assert_eq!(map_key("]", false, false), Some(Action::FftLarger));
        assert_eq!(map_key("w", false, false), Some(Action::CycleWindow));
        for (i, k) in ["1", "2", "3", "4", "5", "6", "7"].iter().enumerate() {
            assert_eq!(
                map_key(k, false, false),
                Some(Action::AddView(ViewKind::ALL[i]))
            );
        }
        assert_eq!(map_key("x", false, false), Some(Action::RemoveView));
        assert_eq!(map_key("m", false, false), Some(Action::AddMesh));
        assert_eq!(map_key("space", false, false), Some(Action::TogglePause));
        assert_eq!(map_key("left", false, false), Some(Action::Seek(-1)));
        assert_eq!(map_key("right", false, false), Some(Action::Seek(1)));
        assert_eq!(map_key("s", false, false), Some(Action::Snapshot));
        assert_eq!(map_key("r", false, false), Some(Action::ToggleRecord));
        // cap:zoom (T14)
        assert_eq!(map_key("z", false, false), Some(Action::ZoomIn));
        assert_eq!(map_key("z", true, false), Some(Action::ZoomOut));
        assert_eq!(map_key("Z", false, false), Some(Action::ZoomOut));
    }

    #[test]
    fn g01_keymap_modifiers_and_unknown() {
        assert_eq!(map_key("q", false, true), Some(Action::Quit));
        assert_eq!(map_key("s", false, true), None);
        assert_eq!(map_key("tab", true, false), Some(Action::FocusPrev));
        assert_eq!(map_key("tab", false, false), Some(Action::FocusNext));
        assert_eq!(map_key("8", false, false), None);
        assert_eq!(map_key("f13", false, false), None);
        assert_eq!(map_key("", false, false), None);
    }

    #[test]
    fn g01_view_kinds() {
        assert!(ViewKind::Mesh3d.is_3d() && ViewKind::Tunnel.is_3d());
        assert!(!ViewKind::Spectrum.is_3d());
        assert_eq!(ViewKind::ALL.len(), 7);
        assert_eq!(ViewKind::Waterfall.title(), "WATERFALL");
    }
}
