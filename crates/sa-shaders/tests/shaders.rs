//! R-03 (diff part) and theme/palette contracts for sa-shaders.

use sa_shaders::generate::{GENERATED_HEADER, generate_all, validate};
use sa_shaders::{
    PALETTE_LEN, SHADERS, THEME_JSON, build_palette, palette_names, palette_rgba, parse_hex,
    srgb8_lightness, theme,
};
use std::path::PathBuf;

const EXPECTED: &[&str] = &[
    "grid_floor",
    "mesh_surface",
    "waterfall",
    "strip",
    "trace",
    "points",
    "bloom",
];

fn gen_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web/src/gen")
}

#[test]
fn r03_every_shader_parses_and_validates() {
    let names: Vec<&str> = SHADERS.iter().map(|(n, _)| *n).collect();
    assert_eq!(names, EXPECTED);
    for (name, src) in SHADERS {
        let (module, _) = validate(name, src).unwrap_or_else(|e| panic!("{e}"));
        assert!(!module.entry_points.is_empty(), "{name}: no entry points");
    }
}

#[test]
fn r03_glsl_es300_generated_for_every_entry_point() {
    let files = generate_all().expect("generation succeeds");
    let mut glsl = 0;
    for (name, src) in SHADERS {
        let (module, _) = validate(name, src).unwrap();
        for ep in &module.entry_points {
            let hit = files.iter().any(|f| {
                f.path.starts_with(&format!("{name}."))
                    && f.contents.contains(&format!("entry: {} ", ep.name))
            });
            assert!(hit, "{name}::{} has no generated GLSL", ep.name);
        }
    }
    for f in files.iter().filter(|f| f.path.ends_with(".glsl")) {
        glsl += 1;
        let mut lines = f.contents.lines();
        assert_eq!(lines.next(), Some("#version 300 es"), "{}", f.path);
        assert_eq!(lines.next(), Some(GENERATED_HEADER), "{}", f.path);
        assert!(f.contents.contains("void main()"), "{}", f.path);
    }
    assert!(
        glsl >= 14,
        "expected a vertex+fragment pair per module, got {glsl}"
    );
    for json in ["shaders.json", "palettes.json", "theme.json"] {
        let f = files.iter().find(|f| f.path == json).expect(json);
        serde_json::from_str::<serde_json::Value>(&f.contents).expect(json);
    }
}

#[test]
fn r03_generated_files_up_to_date() {
    let dir = gen_dir();
    for f in generate_all().unwrap() {
        let on_disk = std::fs::read_to_string(dir.join(&f.path)).unwrap_or_else(|_| {
            panic!(
                "web/src/gen/{} missing; run `cargo run -p sa-shaders --bin shadergen`",
                f.path
            )
        });
        assert!(
            on_disk == f.contents,
            "web/src/gen/{} is stale; run `cargo run -p sa-shaders --bin shadergen`",
            f.path
        );
    }
}

fn globals_block(src: &str) -> &str {
    let start = src.find("struct Globals {").expect("Globals struct");
    let end = start + src[start..].find("};").expect("Globals end");
    &src[start..end]
}

#[test]
fn r03_globals_uniform_identical_everywhere() {
    let reference = globals_block(SHADERS[0].1);
    for (name, src) in SHADERS {
        assert_eq!(globals_block(src), reference, "{name}: Globals differs");
        assert!(
            src.contains("@group(0) @binding(0) var<uniform> globals: Globals;"),
            "{name}: Globals not at group 0 binding 0"
        );
    }
}

#[test]
fn r03_uniform_structs_are_std140_sized() {
    for (name, src) in SHADERS {
        let (module, _) = validate(name, src).unwrap();
        for (_, gv) in module.global_variables.iter() {
            if gv.space != naga::AddressSpace::Uniform {
                continue;
            }
            if let naga::TypeInner::Struct { span, .. } = module.types[gv.ty].inner {
                assert_eq!(span % 16, 0, "{name}: uniform span {span} not 16-aligned");
                if module.types[gv.ty].name.as_deref() == Some("Globals") {
                    assert_eq!(span, 128, "{name}: Globals must be 128 bytes");
                }
            }
        }
    }
}

#[test]
fn r03_header_documents_every_binding() {
    for (name, src) in SHADERS {
        let header: String = src
            .lines()
            .take_while(|l| l.starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            header.contains("Bind groups:"),
            "{name}: header lacks bind groups"
        );
        let (module, _) = validate(name, src).unwrap();
        for (_, gv) in module.global_variables.iter() {
            if let Some(rb) = &gv.binding {
                let tag = format!("@group({}) @binding({})", rb.group, rb.binding);
                assert!(header.contains(&tag), "{name}: header does not list {tag}");
            }
        }
    }
}

#[test]
fn theme_parses() {
    let t = theme();
    assert_eq!(t.name, "tron");
    assert!(t.fog.density > 0.0);
    assert!(t.bloom.threshold > 0.0 && t.bloom.intensity > 0.0);
    for c in [
        &t.background,
        &t.fog.color,
        &t.grid.major,
        &t.grid.minor,
        &t.grid.floor,
    ] {
        assert!(parse_hex(c).is_some(), "bad color {c}");
    }
    for c in t.accents.values() {
        assert!(parse_hex(c).is_some(), "bad accent {c}");
    }
    // The typed view round-trips every key of the raw JSON (no silently dropped fields).
    let raw: serde_json::Value = serde_json::from_str(THEME_JSON).unwrap();
    let typed = serde_json::to_value(&t).unwrap();
    assert_eq!(raw, typed);
}

#[test]
fn palettes_start_dark_end_bright_and_are_monotonic() {
    let names = palette_names();
    assert_eq!(names, ["synthwave", "tron-ember", "tron-ice"]);
    for n in &names {
        let p = palette_rgba(n).expect(n);
        let l: Vec<f64> = (0..PALETTE_LEN)
            .map(|i| srgb8_lightness([p[i * 4], p[i * 4 + 1], p[i * 4 + 2]]))
            .collect();
        assert!(l[0] < 0.25, "{n}: starts at L={}", l[0]);
        assert!(
            l[PALETTE_LEN - 1] > 0.85,
            "{n}: ends at L={}",
            l[PALETTE_LEN - 1]
        );
        for i in 1..PALETTE_LEN {
            // 8-bit quantization may wobble by a hair; anything more is a real reversal.
            assert!(
                l[i] + 2e-3 >= l[i - 1],
                "{n}: L drops at {i}: {} -> {}",
                l[i - 1],
                l[i]
            );
        }
        assert!((0..PALETTE_LEN).all(|i| p[i * 4 + 3] == 255), "{n}: alpha");
    }
}

#[test]
fn palette_endpoints_match_theme_stops() {
    let t = theme();
    for (n, stops) in &t.palettes {
        let p = palette_rgba(n).unwrap();
        let first = parse_hex(&stops[0]).unwrap();
        let last = parse_hex(stops.last().unwrap()).unwrap();
        let close = |a: &[u8], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1);
        assert!(
            close(&p[0..3], first),
            "{n}: first entry {:?} vs {first:?}",
            &p[0..3]
        );
        let e = (PALETTE_LEN - 1) * 4;
        assert!(
            close(&p[e..e + 3], last),
            "{n}: last entry {:?} vs {last:?}",
            &p[e..e + 3]
        );
    }
}

#[test]
fn palette_unknown_or_bad_stops() {
    assert!(palette_rgba("no-such-palette").is_none());
    assert!(build_palette(&[]).is_none());
    assert!(build_palette(&["#zzzzzz".to_string()]).is_none());
    let single = build_palette(&["#102030".to_string()]).unwrap();
    assert_eq!(&single[0..4], &single[(PALETTE_LEN - 1) * 4..]);
}
