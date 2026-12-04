//! X-01: keyboard-driven tests of the GPUI app on gpui's headless test platform (no display,
//! no GPU: `no_mesh` keeps 3D panels CPU-free). Keys go through the real `on_key_down` path.

use std::path::PathBuf;
use std::sync::OnceLock;

use gpui::{Entity, TestAppContext, VisualTestContext};
use hertzscape_gpui::cli::Args;
use hertzscape_gpui::data;
use hertzscape_gpui::keymap::ViewKind;
use hertzscape_gpui::ui::HertzscapeApp;
use sa_core::AnalyzerConfig;

/// Snapshots and recordings land in the working directory: point it at a scratch dir once.
fn workdir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("x01-keyboard-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::env::set_current_dir(&d).unwrap();
        d
    })
}

fn files(ext: &str) -> Vec<PathBuf> {
    std::fs::read_dir(workdir())
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == ext))
        .collect()
}

fn open(cx: &mut TestAppContext) -> (Entity<HertzscapeApp>, &mut VisualTestContext) {
    workdir();
    let args = Args {
        source: Some("gen:sine".into()),
        no_mesh: true,
        ..Args::default()
    };
    let link = data::spawn_local("gen:sine", AnalyzerConfig::default(), true).unwrap();
    cx.add_window_view(|window, cx| HertzscapeApp::new(args, link, window, cx))
}

fn read<R>(
    app: &Entity<HertzscapeApp>,
    cx: &mut VisualTestContext,
    f: impl FnOnce(&HertzscapeApp) -> R,
) -> R {
    app.update(cx, |a, _| f(a))
}

// cap:record
#[test]
fn x01_key_r_toggles_record() {
    let mut cx = TestAppContext::single();
    let (app, cx) = open(&mut cx);
    let before = files("glfs").len();
    assert!(!read(&app, cx, |a| a.is_recording()));
    cx.simulate_keystrokes("r");
    assert!(read(&app, cx, |a| a.is_recording()));
    assert_eq!(files("glfs").len(), before + 1, "recording file created");
    cx.simulate_keystrokes("r");
    assert!(!read(&app, cx, |a| a.is_recording()));
}

// cap:views
#[test]
fn x01_keys_1_to_7_add_and_x_removes_views() {
    let mut cx = TestAppContext::single();
    let (app, cx) = open(&mut cx);
    let n0 = read(&app, cx, |a| a.panels_for_test().len());
    assert!(n0 >= 5, "default layout");
    cx.simulate_keystrokes("x");
    assert_eq!(read(&app, cx, |a| a.panels_for_test().len()), n0 - 1);
    cx.simulate_keystrokes("7");
    let kinds: Vec<ViewKind> = read(&app, cx, |a| {
        a.panels_for_test().into_iter().map(|p| p.0).collect()
    });
    assert_eq!(kinds.len(), n0);
    assert_eq!(kinds.last(), Some(&ViewKind::Tunnel));
}

// cap:multi-mesh
#[test]
fn x01_key_m_adds_meshes_with_distinct_palettes() {
    let mut cx = TestAppContext::single();
    let (app, cx) = open(&mut cx);
    cx.simulate_keystrokes("m m");
    let meshes: Vec<String> = read(&app, cx, |a| {
        a.panels_for_test()
            .into_iter()
            .filter(|p| p.0 == ViewKind::Mesh3d)
            .map(|p| p.1)
            .collect()
    });
    assert_eq!(meshes.len(), 2);
    assert_ne!(
        meshes[0], meshes[1],
        "each extra mesh takes the next palette"
    );
}

// cap:transport
#[test]
fn x01_key_space_pauses_and_resumes() {
    let mut cx = TestAppContext::single();
    let (app, cx) = open(&mut cx);
    cx.simulate_keystrokes("space");
    assert!(read(&app, cx, |a| a.is_paused()));
    cx.simulate_keystrokes("space");
    assert!(!read(&app, cx, |a| a.is_paused()));
}

// cap:configure
#[test]
fn x01_keys_brackets_and_w_reconfigure() {
    let mut cx = TestAppContext::single();
    let (app, cx) = open(&mut cx);
    let c0 = read(&app, cx, |a| a.analyzer_config().clone());
    cx.simulate_keystrokes("]");
    assert_eq!(
        read(&app, cx, |a| a.analyzer_config().fft_size),
        c0.fft_size * 2
    );
    cx.simulate_keystrokes("[ [");
    assert_eq!(
        read(&app, cx, |a| a.analyzer_config().fft_size),
        c0.fft_size / 2
    );
    cx.simulate_keystrokes("w");
    assert_ne!(read(&app, cx, |a| a.analyzer_config().window), c0.window);
}

// cap:open-source
// cap:list-sources
#[test]
fn x01_key_o_picker_lists_sources_and_opens_one() {
    let mut cx = TestAppContext::single();
    let (app, cx) = open(&mut cx);
    cx.simulate_keystrokes("o");
    let (items, sel) = read(&app, cx, |a| a.picker_for_test()).expect("picker open");
    let want: Vec<String> = sa_ingest::list_sources()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(items, want);
    assert!(items.len() >= 2);
    let target = items[(sel + 1).min(items.len() - 1)].clone();
    cx.simulate_keystrokes("down enter");
    assert!(read(&app, cx, |a| a.picker_for_test()).is_none());
    assert_eq!(read(&app, cx, |a| a.source_label().to_string()), target);
    // Escape closes without opening.
    cx.simulate_keystrokes("o escape");
    assert!(read(&app, cx, |a| a.picker_for_test()).is_none());
    assert_eq!(read(&app, cx, |a| a.source_label().to_string()), target);
}

// cap:export
#[test]
fn x01_key_s_writes_png_json_csv_snapshot() {
    let mut cx = TestAppContext::single();
    let (_app, cx) = open(&mut cx);
    let before = files("json").len();
    cx.simulate_keystrokes("s");
    assert_eq!(files("json").len(), before + 1);
    assert!(!files("png").is_empty() && !files("csv").is_empty());
}
