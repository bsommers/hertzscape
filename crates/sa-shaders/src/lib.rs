//! Hertzscape single source of truth for GPU visuals.
//!
//! * [`SHADERS`]: every WGSL module in `shaders/` (consumed by `sa-render` through wgpu).
//! * [`theme`]: the parsed `theme/tron.json`.
//! * [`palette_rgba`]: 256-entry RGBA8 palette rows interpolated in OKLab from the theme stops.
//! * [`generate`]: naga validation + GLSL ES 3.00 emission used by the `shadergen` binary to write
//!   `web/src/gen/` for the three.js viewer.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod generate;

/// `(name, WGSL source)` for every shader module, in a stable order.
pub const SHADERS: &[(&str, &str)] = &[
    (
        "grid_floor",
        include_str!("../../../shaders/grid_floor.wgsl"),
    ),
    (
        "mesh_surface",
        include_str!("../../../shaders/mesh_surface.wgsl"),
    ),
    ("waterfall", include_str!("../../../shaders/waterfall.wgsl")),
    ("strip", include_str!("../../../shaders/strip.wgsl")),
    ("trace", include_str!("../../../shaders/trace.wgsl")),
    ("points", include_str!("../../../shaders/points.wgsl")),
    ("bloom", include_str!("../../../shaders/bloom.wgsl")),
];

/// Raw `theme/tron.json`.
pub const THEME_JSON: &str = include_str!("../../../theme/tron.json");

/// Number of entries in one palette row.
pub const PALETTE_LEN: usize = 256;

/// Look up a shader's WGSL source by name.
pub fn shader(name: &str) -> Option<&'static str> {
    SHADERS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fog {
    pub color: String,
    pub density: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridColors {
    pub floor: String,
    pub major: String,
    pub minor: String,
    pub glow: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bloom {
    pub threshold: f64,
    pub intensity: f64,
    pub radius: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scanline {
    pub opacity: f64,
    pub grain: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    pub primary: String,
    pub muted: String,
    pub font: String,
}

/// Typed view of `theme/tron.json`. Colors are `#rrggbb` sRGB hex strings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    pub name: String,
    pub background: String,
    pub fog: Fog,
    pub grid: GridColors,
    /// Palette name -> color stops (dark to bright), evenly spaced.
    pub palettes: BTreeMap<String, Vec<String>>,
    pub accents: BTreeMap<String, String>,
    pub bloom: Bloom,
    pub scanline: Scanline,
    pub text: TextStyle,
}

/// The built-in theme. Panics only if the embedded `tron.json` is malformed (covered by tests).
pub fn theme() -> Theme {
    serde_json::from_str(THEME_JSON).expect("theme/tron.json is valid")
}

/// Parse `#rrggbb` (or `rrggbb`) into sRGB bytes.
pub fn parse_hex(hex: &str) -> Option<[u8; 3]> {
    let h = hex.strip_prefix('#').unwrap_or(hex);
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// sRGB hex -> linear rgb floats (for uniforms such as `Globals.fog_color`).
pub fn hex_to_linear(hex: &str) -> Option<[f32; 3]> {
    let c = parse_hex(hex)?;
    Some(c.map(|v| srgb_to_linear(f64::from(v) / 255.0) as f32))
}

fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Linear sRGB -> OKLab (Björn Ottosson).
pub fn linear_to_oklab([r, g, b]: [f64; 3]) -> [f64; 3] {
    let l = 0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b;
    let m = 0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b;
    let s = 0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b;
    let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
    [
        0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s,
    ]
}

/// OKLab -> linear sRGB.
pub fn oklab_to_linear([ll, a, b]: [f64; 3]) -> [f64; 3] {
    let l = ll + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m = ll - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s = ll - 0.089_484_177_5 * a - 1.291_485_548 * b;
    let (l, m, s) = (l * l * l, m * m * m, s * s * s);
    [
        4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
        -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
        -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s,
    ]
}

/// OKLab lightness of an sRGB byte triple (0 = black, 1 = white).
pub fn srgb8_lightness(c: [u8; 3]) -> f64 {
    linear_to_oklab(c.map(|v| srgb_to_linear(f64::from(v) / 255.0)))[0]
}

/// Interpolate evenly spaced sRGB stops in OKLab into a 256-entry RGBA8 row.
/// Returns `None` if there are no stops or a stop is not `#rrggbb`.
pub fn build_palette(stops: &[String]) -> Option<[u8; PALETTE_LEN * 4]> {
    let labs: Vec<[f64; 3]> = stops
        .iter()
        .map(|s| {
            parse_hex(s).map(|c| linear_to_oklab(c.map(|v| srgb_to_linear(f64::from(v) / 255.0))))
        })
        .collect::<Option<_>>()?;
    let first = *labs.first()?;
    let mut out = [0u8; PALETTE_LEN * 4];
    let segs = labs.len() - 1;
    for i in 0..PALETTE_LEN {
        let lab = if segs == 0 {
            first
        } else {
            let t = i as f64 / (PALETTE_LEN - 1) as f64 * segs as f64;
            let k = (t.floor() as usize).min(segs - 1);
            let f = t - k as f64;
            let (a, b) = (labs[k], labs[k + 1]);
            [
                a[0] + (b[0] - a[0]) * f,
                a[1] + (b[1] - a[1]) * f,
                a[2] + (b[2] - a[2]) * f,
            ]
        };
        let rgb = oklab_to_linear(lab);
        for (c, v) in rgb.iter().enumerate() {
            out[i * 4 + c] = (linear_to_srgb(*v) * 255.0).round() as u8;
        }
        out[i * 4 + 3] = 255;
    }
    Some(out)
}

/// 256-entry RGBA8 (sRGB-encoded) palette row for a theme palette name, e.g. `"tron-ice"`.
/// Upload as an `Rgba8UnormSrgb` texture (one row per palette) and sample by normalized power.
pub fn palette_rgba(name: &str) -> Option<[u8; PALETTE_LEN * 4]> {
    build_palette(theme().palettes.get(name)?)
}

/// Palette names in a stable (sorted) order; the row index of each palette in a stacked
/// 256 x N palette texture is its position here.
pub fn palette_names() -> Vec<String> {
    theme().palettes.keys().cloned().collect()
}
