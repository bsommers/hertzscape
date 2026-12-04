//! The GPUI window: Tron-styled chrome (top bar, panels, status bar), keyboard map, and the
//! native 2D views painted with `canvas` + `paint_path` / `paint_quad` / `paint_image`.
//! 3D panels show the newest offscreen sa-render image from their `MeshWorker`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Background, Bounds, BoxShadow, Context, Corners, FocusHandle, Hsla, KeyDownEvent,
    PathBuilder, Pixels, Point, RenderImage, SharedString, Task, TextAlign, TextRun, Window,
    canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, relative, size,
};
use sa_core::{AnalyzerConfig, Averaging, FrameKind, Window as FftWindow};
use sa_proto::StreamState;

use crate::axis::FreqAxis;
use crate::cli::Args;
use crate::data::{Cmd, DataLink, Event};
use crate::export::{Recorder, snapshot};
use crate::gfx::render_image;
use crate::headless::DB_RANGE;
use crate::heatmap::{Palette, build_strip_bgra, build_waterfall_bgra, palette};
use crate::keymap::{Action, KEY_HINTS, ViewKind, map_key};
use crate::mesh::{MeshWorker, mesh_spec, tunnel_spec};
use crate::model::{Model, RateMeter, fmt_hz, fmt_hz_step};

const MAX_PANELS: usize = 8;
const MAX_3D: usize = 4;
const POLL: Duration = Duration::from_millis(4);

/// Theme colours resolved from `theme/tron.json`.
#[derive(Clone, Copy)]
pub struct Colors {
    pub bg: Hsla,
    pub panel: Hsla,
    pub cyan: Hsla,
    pub magenta: Hsla,
    pub amber: Hsla,
    pub lime: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub grid_major: Hsla,
    pub grid_minor: Hsla,
    pub floor: Hsla,
}

fn hex(s: &str, fallback: u32) -> Hsla {
    let v = sa_shaders::parse_hex(s)
        .map(|[r, g, b]| (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b))
        .unwrap_or(fallback);
    gpui::rgb(v).into()
}

impl Colors {
    pub fn from_theme() -> Self {
        let t = sa_shaders::theme();
        let acc = |k: &str, f: u32| hex(t.accents.get(k).map(String::as_str).unwrap_or(""), f);
        Self {
            bg: hex(&t.background, 0x02040a),
            panel: hex(&t.fog.color, 0x030a18),
            cyan: acc("cyan", 0x18e0ff),
            magenta: acc("magenta", 0xff2fb4),
            amber: acc("amber", 0xffb000),
            lime: acc("lime", 0x7dff4d),
            text: hex(&t.text.primary, 0xc8f6ff),
            muted: hex(&t.text.muted, 0x5c8aa0),
            grid_major: hex(&t.grid.major, 0x18e0ff),
            grid_minor: hex(&t.grid.minor, 0x0a5f7a),
            floor: hex(&t.grid.floor, 0x0b3d5c),
        }
    }
}

fn alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a, ..c }
}

struct Panel {
    kind: ViewKind,
    palette: String,
    mesh: Option<MeshWorker>,
    image: Option<Arc<RenderImage>>,
    fps: RateMeter,
}

struct Picker {
    items: Vec<String>,
    sel: usize,
}

pub struct HertzscapeApp {
    args: Args,
    link: DataLink,
    model: Model,
    cfg: AnalyzerConfig,
    palettes: Vec<String>,
    palette_idx: usize,
    pal: Palette,
    panels: Vec<Panel>,
    focused: usize,
    paused: bool,
    peak_hold: bool,
    wf_img: Option<Arc<RenderImage>>,
    strip_img: Option<Arc<RenderImage>>,
    to_drop: Vec<Arc<RenderImage>>,
    ui_fps: RateMeter,
    last_frame: Instant,
    started: Instant,
    picker: Option<Picker>,
    toast: Option<(String, Instant, bool)>,
    recorder: Option<Recorder>,
    last_t_ns: u64,
    focus: FocusHandle,
    font: SharedString,
    c: Colors,
    _poll: Task<()>,
}

/// First installed family from the theme font stack, else a common monospace.
pub fn pick_font(installed: &[String]) -> SharedString {
    let theme = sa_shaders::theme();
    let wanted = theme
        .text
        .font
        .split(',')
        .map(|s| s.trim().trim_matches('"').to_string())
        .chain(
            [
                "JetBrains Mono",
                "DejaVu Sans Mono",
                "Liberation Mono",
                "Noto Sans Mono",
            ]
            .map(String::from),
        );
    for w in wanted {
        if installed.iter().any(|f| f.eq_ignore_ascii_case(&w)) {
            return w.into();
        }
    }
    "monospace".into()
}

impl HertzscapeApp {
    pub fn new(args: Args, link: DataLink, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let font = pick_font(&cx.text_system().all_font_names());
        let palettes = sa_shaders::palette_names();
        let palette_idx = palettes
            .iter()
            .position(|p| *p == args.palette)
            .unwrap_or(0);
        let pal = palette(&args.palette);
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update(cx, |app, cx| app.poll(cx)).is_err() {
                    break;
                }
            }
        });
        let mut app = Self {
            cfg: args.analyzer(),
            args,
            link,
            model: Model::new(),
            palettes,
            palette_idx,
            pal,
            panels: Vec::new(),
            focused: 0,
            paused: false,
            peak_hold: true,
            wf_img: None,
            strip_img: None,
            to_drop: Vec::new(),
            ui_fps: RateMeter::default(),
            last_frame: Instant::now(),
            started: Instant::now(),
            picker: None,
            toast: None,
            recorder: None,
            last_t_ns: 0,
            focus,
            font,
            c: Colors::from_theme(),
            _poll: poll,
        };
        let mut kinds = vec![
            ViewKind::Spectrum,
            ViewKind::Waterfall,
            ViewKind::Strip,
            ViewKind::Scope,
            ViewKind::Constellation,
        ];
        if !app.args.no_mesh {
            kinds.insert(0, ViewKind::Mesh3d);
        }
        for k in kinds {
            app.add_panel(k);
        }
        app.focused = 0;
        app
    }

    fn palette_name(&self) -> &str {
        &self.palettes[self.palette_idx]
    }

    // Read-only state for tests (X-01); no behavior.
    #[doc(hidden)]
    pub fn panels_for_test(&self) -> Vec<(ViewKind, String)> {
        self.panels
            .iter()
            .map(|p| (p.kind, p.palette.clone()))
            .collect()
    }
    #[doc(hidden)]
    pub fn is_recording(&self) -> bool {
        self.recorder.is_some()
    }
    #[doc(hidden)]
    pub fn is_paused(&self) -> bool {
        self.paused
    }
    #[doc(hidden)]
    pub fn analyzer_config(&self) -> &AnalyzerConfig {
        &self.cfg
    }
    #[doc(hidden)]
    pub fn picker_for_test(&self) -> Option<(Vec<String>, usize)> {
        self.picker.as_ref().map(|p| (p.items.clone(), p.sel))
    }
    #[doc(hidden)]
    pub fn source_label(&self) -> &str {
        &self.link.label
    }

    fn add_panel(&mut self, kind: ViewKind) {
        if self.panels.len() >= MAX_PANELS {
            self.notify_toast("panel limit reached", true);
            return;
        }
        let palette = if kind == ViewKind::Mesh3d {
            // Each extra mesh takes the next palette so they are easy to tell apart.
            let n = self.panels.iter().filter(|p| p.kind.is_3d()).count();
            self.palettes[(self.palette_idx + n) % self.palettes.len()].clone()
        } else {
            self.palette_name().to_string()
        };
        let mesh = if kind.is_3d() && !self.args.no_mesh {
            if self.panels.iter().filter(|p| p.mesh.is_some()).count() >= MAX_3D {
                self.notify_toast("3D panel limit reached", true);
                return;
            }
            let spec = if kind == ViewKind::Tunnel {
                tunnel_spec()
            } else {
                mesh_spec(&palette)
            };
            Some(MeshWorker::spawn(spec, 960, 540, self.args.mesh_scale))
        } else {
            None
        };
        self.panels.push(Panel {
            kind,
            palette,
            mesh,
            image: None,
            fps: RateMeter::default(),
        });
        self.focused = self.panels.len() - 1;
    }

    fn notify_toast(&mut self, msg: impl Into<String>, error: bool) {
        self.toast = Some((msg.into(), Instant::now(), error));
    }

    /// Drain the data path and the 3D workers. Runs every few ms on the foreground executor.
    fn poll(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut changed = false;
        for ev in self.link.drain() {
            if let Event::Frame(f) = &ev {
                for p in &self.panels {
                    if let Some(m) = &p.mesh {
                        m.push(f);
                    }
                }
                if f.kind == FrameKind::PowerDb {
                    self.last_t_ns = f.t_ns;
                }
                if let Some(r) = &mut self.recorder
                    && let Err(e) = r.write(f)
                {
                    self.toast = Some((format!("record: {e}"), now, true));
                    self.recorder = None;
                }
            }
            if let Event::Error(e) = &ev {
                self.toast = Some((e.clone(), now, true));
            }
            changed |= self.model.apply(ev, now);
        }
        for p in &mut self.panels {
            if let Some(m) = &p.mesh
                && let Some(img) = m.take()
                && let Some(ri) = render_image(img.w, img.h, img.bgra)
            {
                if let Some(old) = p.image.replace(ri) {
                    self.to_drop.push(old);
                }
                p.fps.tick(now);
                changed = true;
            }
        }
        if let Some(secs) = self.args.exit_after
            && self.started.elapsed().as_secs_f32() >= secs
        {
            self.print_summary();
            cx.quit();
        }
        if changed {
            cx.notify();
        }
    }

    pub fn print_summary(&mut self) {
        let now = Instant::now();
        let mut s = format!(
            "{}: ui {:.0} fps, in {:.0} frames/s, frames {}, queue drops {}, seq gaps {}",
            crate::APP_NAME,
            self.ui_fps.rate(now),
            self.model.fps_in.rate(now),
            self.model.stats.frames,
            self.link
                .counters
                .dropped
                .load(std::sync::atomic::Ordering::Relaxed),
            self.model.stats.seq_gaps
        );
        for p in &mut self.panels {
            if let Some(m) = &p.mesh {
                let st = m.stats();
                s.push_str(&format!(
                    "; {} shown {:.1} fps, worker {:.1} fps at {}x{} scale {} (render {:.2} ms, readback {:.2} ms, stale {}){}",
                    p.kind.title(),
                    p.fps.rate(now),
                    st.fps,
                    st.size.0,
                    st.size.1,
                    st.scale,
                    st.render_ms,
                    st.readback_ms,
                    st.stale,
                    st.error.map(|e| format!(" error: {e}")).unwrap_or_default()
                ));
            }
        }
        println!("{s}");
    }

    fn configure(&mut self) {
        if let Err(e) = self.cfg.validate() {
            self.notify_toast(e.to_string(), true);
            return;
        }
        self.link.send(Cmd::Configure(self.cfg.clone()));
    }

    fn act(&mut self, a: Action, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.picker {
            match a {
                Action::Up => p.sel = p.sel.saturating_sub(1),
                Action::Down => p.sel = (p.sel + 1).min(p.items.len().saturating_sub(1)),
                Action::Enter => {
                    let uri = p.items.get(p.sel).cloned();
                    self.picker = None;
                    if let Some(uri) = uri {
                        self.link.send(Cmd::Open(uri.clone()));
                        self.link.label = uri.clone();
                        self.paused = false;
                        self.notify_toast(format!("opening {uri}"), false);
                    }
                }
                Action::Escape | Action::OpenPicker => self.picker = None,
                Action::Quit => cx.quit(),
                _ => {}
            }
            cx.notify();
            return;
        }
        match a {
            Action::OpenPicker => {
                let items: Vec<String> = sa_ingest::list_sources()
                    .into_iter()
                    .map(|s| s.id)
                    .collect();
                let sel = items
                    .iter()
                    .position(|i| *i == self.link.label)
                    .unwrap_or(0);
                self.picker = Some(Picker { items, sel });
            }
            Action::FftSmaller | Action::FftLarger => {
                let n = if a == Action::FftLarger {
                    self.cfg.fft_size.saturating_mul(2)
                } else {
                    self.cfg.fft_size / 2
                };
                self.cfg.fft_size = n.clamp(sa_core::limits::FFT_MIN, sa_core::limits::FFT_MAX);
                self.configure();
            }
            Action::ZoomIn | Action::ZoomOut => {
                if let Some(info) = &self.model.info {
                    let focus = self.model.peaks.first().map(|(hz, _)| *hz);
                    let zoom = sa_core::Zoom::stepped(
                        self.cfg.zoom,
                        info.sample_rate,
                        info.center_hz,
                        info.complex,
                        focus,
                        a == Action::ZoomIn,
                    );
                    if zoom != self.cfg.zoom {
                        self.cfg.zoom = zoom;
                        let msg = match zoom {
                            Some(z) => format!(
                                "zoom {} ± {}",
                                fmt_hz_step(z.center_hz, z.span_hz / 100.0),
                                fmt_hz(z.span_hz / 2.0)
                            ),
                            None => "zoom off (full band)".into(),
                        };
                        self.notify_toast(msg, false);
                        self.configure();
                    }
                }
            }
            Action::CycleWindow => {
                self.cfg.window = next_window(self.cfg.window);
                self.configure();
            }
            Action::CycleAveraging => {
                self.cfg.averaging = next_averaging(self.cfg.averaging);
                self.configure();
            }
            Action::CyclePalette => {
                self.palette_idx = (self.palette_idx + 1) % self.palettes.len();
                self.pal = palette(self.palette_name());
                self.model.waterfall_dirty = true;
                self.model.strip_dirty = true;
                let name = self.palette_name().to_string();
                let mut n = 0;
                for p in &mut self.panels {
                    if p.kind == ViewKind::Mesh3d {
                        p.palette =
                            self.palettes[(self.palette_idx + n) % self.palettes.len()].clone();
                        n += 1;
                        if let Some(m) = &p.mesh {
                            m.control(crate::mesh::Ctl::Spec(mesh_spec(&p.palette)));
                        }
                    } else {
                        p.palette = name.clone();
                    }
                }
            }
            Action::AddView(k) => self.add_panel(k),
            Action::AddMesh => self.add_panel(ViewKind::Mesh3d),
            Action::RemoveView => {
                if self.panels.len() > 1 && self.focused < self.panels.len() {
                    let p = self.panels.remove(self.focused);
                    if let Some(img) = p.image {
                        self.to_drop.push(img);
                    }
                    self.focused = self.focused.min(self.panels.len() - 1);
                }
            }
            Action::TogglePause => {
                self.paused = !self.paused;
                self.link
                    .send(if self.paused { Cmd::Pause } else { Cmd::Resume });
            }
            Action::Seek(d) => {
                let seekable = self.model.info.as_ref().is_some_and(|i| i.seekable);
                if seekable || self.link.remote {
                    let t = (self.last_t_ns as f64 / 1e9 + f64::from(d) * 5.0).max(0.0);
                    self.link.send(Cmd::Seek(t));
                    self.notify_toast(format!("seek {t:.1} s"), false);
                } else {
                    self.notify_toast("source is not seekable", true);
                }
            }
            Action::Snapshot => {
                let dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                match snapshot(&dir, &self.model, &self.pal, DB_RANGE) {
                    Ok(p) => {
                        self.notify_toast(format!("saved {}.{{png,json,csv}}", p.display()), false)
                    }
                    Err(e) => self.notify_toast(format!("snapshot: {e}"), true),
                }
            }
            Action::ToggleRecord => match self.recorder.take() {
                Some(r) => {
                    let n = r.frames;
                    match r.finish() {
                        Ok(p) => self
                            .notify_toast(format!("recorded {n} frames to {}", p.display()), false),
                        Err(e) => self.notify_toast(format!("record: {e}"), true),
                    }
                }
                None => {
                    let dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                    match Recorder::create(&dir) {
                        Ok(r) => {
                            self.notify_toast(format!("recording to {}", r.path.display()), false);
                            self.recorder = Some(r);
                        }
                        Err(e) => self.notify_toast(format!("record: {e}"), true),
                    }
                }
            },
            Action::FocusNext => self.focused = (self.focused + 1) % self.panels.len().max(1),
            Action::FocusPrev => {
                let n = self.panels.len().max(1);
                self.focused = (self.focused + n - 1) % n;
            }
            Action::TogglePeakHold => self.peak_hold = !self.peak_hold,
            Action::Quit => {
                self.print_summary();
                cx.quit();
            }
            Action::Escape | Action::Up | Action::Down | Action::Enter => {}
        }
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if let Some(a) = map_key(&k.key, k.modifiers.shift, k.modifiers.control) {
            self.act(a, cx);
        }
    }

    fn refresh_images(&mut self) {
        let m = &mut self.model;
        if m.waterfall_dirty && m.waterfall_w > 0 {
            let h = m.waterfall.capacity();
            let px = build_waterfall_bgra(&m.waterfall, m.waterfall_w, h, &self.pal, DB_RANGE);
            if let Some(img) = render_image(m.waterfall_w as u32, h as u32, px)
                && let Some(old) = self.wf_img.replace(img)
            {
                self.to_drop.push(old);
            }
            m.waterfall_dirty = false;
        }
        if m.strip_dirty && m.strip_bands > 0 {
            let cols = m.strip.capacity();
            let strip_pal = palette("synthwave");
            let px = build_strip_bgra(&m.strip, m.strip_bands, cols, &strip_pal, DB_RANGE);
            if let Some(img) = render_image(cols as u32, m.strip_bands as u32, px)
                && let Some(old) = self.strip_img.replace(img)
            {
                self.to_drop.push(old);
            }
            m.strip_dirty = false;
        }
    }
}

fn next_window(w: FftWindow) -> FftWindow {
    use FftWindow::*;
    match w {
        Hann => Hamming,
        Hamming => Blackman,
        Blackman => BlackmanHarris,
        BlackmanHarris => FlatTop,
        FlatTop => Rect,
        Rect | Kaiser { .. } => Hann,
    }
}

fn next_averaging(a: Averaging) -> Averaging {
    match a {
        Averaging::None => Averaging::Exponential { alpha: 0.3 },
        Averaging::Exponential { .. } => Averaging::PeakHold,
        Averaging::PeakHold => Averaging::MaxDecay { db_per_s: 20.0 },
        Averaging::MaxDecay { .. } => Averaging::None,
    }
}

pub fn window_name(w: FftWindow) -> &'static str {
    match w {
        FftWindow::Rect => "rect",
        FftWindow::Hann => "hann",
        FftWindow::Hamming => "hamming",
        FftWindow::Blackman => "blackman",
        FftWindow::BlackmanHarris => "blackman-harris",
        FftWindow::FlatTop => "flat-top",
        FftWindow::Kaiser { .. } => "kaiser",
    }
}

pub fn averaging_name(a: Averaging) -> String {
    match a {
        Averaging::None => "none".into(),
        Averaging::Exponential { alpha } => format!("exp {alpha:.2}"),
        Averaging::PeakHold => "peak-hold".into(),
        Averaging::MaxDecay { db_per_s } => format!("max-decay {db_per_s:.0}dB/s"),
    }
}

// ---------------------------------------------------------------------------------------
// Painting helpers

#[derive(Clone)]
struct Ink {
    font: SharedString,
    c: Colors,
}

impl Ink {
    /// Paint one line of text; returns its width. `align_right` anchors at `at.x`.
    #[allow(clippy::too_many_arguments)]
    fn text(
        &self,
        w: &mut Window,
        cx: &mut App,
        s: &str,
        at: Point<Pixels>,
        size: f32,
        color: Hsla,
        align_right: bool,
    ) -> Pixels {
        if s.is_empty() {
            return px(0.0);
        }
        let run = TextRun {
            len: s.len(),
            font: gpui::font(self.font.clone()),
            color,
            ..Default::default()
        };
        let line =
            w.text_system()
                .shape_line(SharedString::from(s.to_string()), px(size), &[run], None);
        let width = line.width;
        let origin = if align_right {
            point(at.x - width, at.y)
        } else {
            at
        };
        let _ = line.paint(origin, px(size * 1.25), TextAlign::Left, None, w, cx);
        width
    }
}

fn hline(w: &mut Window, b: Bounds<Pixels>, y: Pixels, color: Hsla) {
    w.paint_quad(fill(
        Bounds::new(point(b.origin.x, y), size(b.size.width, px(1.0))),
        color,
    ));
}

fn vline(w: &mut Window, b: Bounds<Pixels>, x: Pixels, color: Hsla) {
    w.paint_quad(fill(
        Bounds::new(point(x, b.origin.y), size(px(1.0), b.size.height)),
        color,
    ));
}

/// Neon polyline: wide faint halo, mid glow, bright core.
fn glow_line(w: &mut Window, pts: &[Point<Pixels>], color: Hsla, core: f32) {
    if pts.len() < 2 {
        return;
    }
    for (width, a) in [(core * 5.0, 0.10), (core * 2.6, 0.28), (core, 1.0)] {
        let mut pb = PathBuilder::stroke(px(width));
        pb.move_to(pts[0]);
        for p in &pts[1..] {
            pb.line_to(*p);
        }
        if let Ok(path) = pb.build() {
            w.paint_path(path, alpha(color, color.a * a));
        }
    }
}

/// Plot area inside a panel body, leaving room for axis labels.
fn plot_area(b: Bounds<Pixels>, left: f32, bottom: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(b.origin.x + px(left), b.origin.y + px(6.0)),
        size(
            (b.size.width - px(left + 8.0)).max(px(1.0)),
            (b.size.height - px(bottom + 6.0)).max(px(1.0)),
        ),
    )
}

fn db_y(p: Bounds<Pixels>, db: f32) -> Pixels {
    let (lo, hi) = DB_RANGE;
    let t = if db.is_finite() {
        ((db - lo) / (hi - lo)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.origin.y + p.size.height * (1.0 - t)
}

fn db_grid(w: &mut Window, cx: &mut App, ink: &Ink, p: Bounds<Pixels>) {
    let c = ink.c;
    let (lo, hi) = DB_RANGE;
    let mut db = hi;
    while db >= lo {
        let y = db_y(p, db);
        let major = (db as i32) % 20 == 0;
        hline(
            w,
            p,
            y,
            alpha(c.grid_minor, if major { 0.55 } else { 0.25 }),
        );
        if major {
            ink.text(
                w,
                cx,
                &format!("{db:.0}"),
                point(p.origin.x - px(6.0), y - px(6.0)),
                10.0,
                c.muted,
                true,
            );
        }
        db -= 10.0;
    }
}

fn freq_grid(w: &mut Window, cx: &mut App, ink: &Ink, p: Bounds<Pixels>, axis: FreqAxis) {
    let c = ink.c;
    if axis.hi <= axis.lo {
        return;
    }
    let y = p.origin.y + p.size.height + px(3.0);
    let right_edge = p.origin.x + p.size.width;
    let mut last_label_end = p.origin.x - px(100.0);
    let ticks = axis.ticks();
    // Linear (e.g. zoomed) axes: label with enough digits to tell adjacent ticks apart.
    let tick_res = if axis.log || ticks.len() < 2 {
        0.0
    } else {
        (ticks[1] - ticks[0]).abs()
    };
    for (i, f) in ticks.iter().enumerate() {
        let x = p.origin.x + p.size.width * axis.frac(*f);
        let major = if axis.log {
            (f / 10f64.powf(f.log10().floor()) - 1.0).abs() < 1e-6
        } else {
            i % 2 == 0
        };
        vline(w, p, x, alpha(c.grid_minor, if major { 0.5 } else { 0.2 }));
        let s = fmt_hz_step(*f, tick_res);
        let wd = px(s.chars().count() as f32 * 6.2);
        let last = i == ticks.len() - 1;
        let (lx, right) = if last || x + wd > right_edge {
            (x, true)
        } else {
            (x + px(2.0), false)
        };
        let start = if right { lx - wd } else { lx };
        // Keep a gap to the previous label, and leave room for the right-aligned last one.
        let room_for_last = last || x + wd + px(70.0) < right_edge;
        if start > last_label_end + px(10.0) && room_for_last {
            ink.text(w, cx, &s, point(lx, y), 10.0, c.muted, right);
            last_label_end = start + wd;
        }
    }
}

// ---------------------------------------------------------------------------------------
// Views

struct SpectrumData {
    db: Vec<f32>,
    peak: Vec<f32>,
    f_start: f64,
    f_step: f64,
    axis: FreqAxis,
    peaks: Vec<(f64, f32)>,
    peak_hold: bool,
}

fn paint_spectrum(b: Bounds<Pixels>, d: SpectrumData, ink: &Ink, w: &mut Window, cx: &mut App) {
    let c = ink.c;
    let p = plot_area(b, 34.0, 16.0);
    db_grid(w, cx, ink, p);
    freq_grid(w, cx, ink, p, d.axis);
    if d.db.len() < 2 {
        return;
    }
    let cols = (f32::from(p.size.width) as usize).clamp(2, 4096);
    let to_pts = |v: &[f32]| -> Vec<Point<Pixels>> {
        let v = d.axis.columns(v, d.f_start, d.f_step, cols);
        let n = (v.len() - 1).max(1) as f32;
        v.iter()
            .enumerate()
            .map(|(i, db)| point(p.origin.x + p.size.width * (i as f32 / n), db_y(p, *db)))
            .collect()
    };
    let pts = to_pts(&d.db);
    // Filled glow under the trace.
    let mut fb = PathBuilder::fill();
    let base = p.origin.y + p.size.height;
    fb.move_to(point(pts[0].x, base));
    for q in &pts {
        fb.line_to(*q);
    }
    fb.line_to(point(pts[pts.len() - 1].x, base));
    fb.close();
    if let Ok(path) = fb.build() {
        let g: Background = linear_gradient(
            180.0,
            linear_color_stop(alpha(c.cyan, 0.32), 0.0),
            linear_color_stop(alpha(c.cyan, 0.0), 1.0),
        );
        w.paint_path(path, g);
    }
    if d.peak_hold && d.peak.len() == d.db.len() {
        let pk = to_pts(&d.peak);
        let mut pb = PathBuilder::stroke(px(1.0));
        pb.move_to(pk[0]);
        for q in &pk[1..] {
            pb.line_to(*q);
        }
        if let Ok(path) = pb.build() {
            w.paint_path(path, alpha(c.magenta, 0.75));
        }
    }
    glow_line(w, &pts, c.cyan, 1.4);
    // Peak markers + labels (top 4), labels stacked so they never overlap.
    if d.axis.hi > d.axis.lo {
        let mut marks = Vec::new();
        for (hz, db) in d.peaks.iter().take(4) {
            let x = p.origin.x + p.size.width * d.axis.frac(*hz);
            let y = db_y(p, *db);
            let s = px(4.0);
            w.paint_quad(fill(
                Bounds::new(point(x - s, y - s), size(s * 2.0, s * 2.0)),
                alpha(c.amber, 0.25),
            ));
            w.paint_quad(fill(
                Bounds::new(point(x - px(1.5), y - px(1.5)), size(px(3.0), px(3.0))),
                c.amber,
            ));
            marks.push((
                f32::from(x),
                f32::from(y),
                format!("{} {db:.1} dB", fmt_hz_step(*hz, d.f_step)),
            ));
        }
        let boxes: Vec<(f32, f32, f32)> = marks
            .iter()
            .map(|(x, y, l)| (*x, *y, l.chars().count() as f32 * LABEL_SIZE * 0.6))
            .collect();
        let placed = layout_labels(
            &boxes,
            f32::from(p.origin.x),
            f32::from(p.origin.x + p.size.width),
            f32::from(p.origin.y),
        );
        for ((x, y, label), (lx, ly)) in marks.iter().zip(placed) {
            // Leader from marker to label.
            let mut pb = PathBuilder::stroke(px(1.0));
            pb.move_to(point(px(*x), px(*y - 5.0)));
            pb.line_to(point(px(*x), px(ly + LABEL_SIZE + 1.0)));
            if let Ok(path) = pb.build() {
                w.paint_path(path, alpha(c.amber, 0.35));
            }
            ink.text(
                w,
                cx,
                label,
                point(px(lx), px(ly)),
                LABEL_SIZE,
                c.amber,
                false,
            );
        }
    }
}

const LABEL_SIZE: f32 = 10.5;

/// Place peak labels (`x`, `y` of the marker, label `width`) above their markers, inside
/// `[left, right]`, never overlapping: each label is lifted one line at a time until it
/// clears the labels already placed. Returns the top-left of every label.
pub fn layout_labels(
    marks: &[(f32, f32, f32)],
    left: f32,
    right: f32,
    top: f32,
) -> Vec<(f32, f32)> {
    let line = LABEL_SIZE * 1.4;
    let mut order: Vec<usize> = (0..marks.len()).collect();
    order.sort_by(|a, b| marks[*a].0.total_cmp(&marks[*b].0));
    let mut out = vec![(0.0, 0.0); marks.len()];
    let mut placed: Vec<(f32, f32, f32)> = Vec::new(); // x0, x1, y
    for i in order {
        let (x, y, wd) = marks[i];
        let lx = (x + 4.0).min(right - wd).max(left);
        let mut ly = (y - line - 6.0).max(top);
        for _ in 0..marks.len() * 2 + 1 {
            let hit = placed
                .iter()
                .any(|&(a, b, py)| lx < b + 4.0 && lx + wd + 4.0 > a && (ly - py).abs() < line);
            if !hit {
                break;
            }
            ly -= line;
            if ly < top {
                ly = top + line * placed.len() as f32;
            }
        }
        placed.push((lx, lx + wd, ly));
        out[i] = (lx, ly);
    }
    out
}

fn paint_image_view(
    b: Bounds<Pixels>,
    img: Option<Arc<RenderImage>>,
    w: &mut Window,
    cx: &mut App,
    ink: &Ink,
    waiting: &str,
) -> Option<Bounds<Pixels>> {
    match img {
        Some(img) => {
            let _ = w.paint_image(b, b, Corners::default(), img, 0, false);
            Some(b)
        }
        None => {
            ink.text(
                w,
                cx,
                waiting,
                point(b.origin.x + px(10.0), b.origin.y + px(10.0)),
                11.0,
                ink.c.muted,
                false,
            );
            None
        }
    }
}

/// Faint CRT scanlines over an image view.
fn scanlines(w: &mut Window, b: Bounds<Pixels>) {
    let opacity = sa_shaders::theme().scanline.opacity as f32;
    let mut y = b.origin.y;
    let end = b.origin.y + b.size.height;
    while y < end {
        w.paint_quad(fill(
            Bounds::new(point(b.origin.x, y), size(b.size.width, px(1.0))),
            Hsla {
                h: 0.0,
                s: 0.0,
                l: 0.0,
                a: opacity * 2.5,
            },
        ));
        y += px(3.0);
    }
}

fn paint_waterfall(
    b: Bounds<Pixels>,
    img: Option<Arc<RenderImage>>,
    axis: FreqAxis,
    ink: &Ink,
    w: &mut Window,
    cx: &mut App,
) {
    let p = plot_area(b, 6.0, 16.0);
    if paint_image_view(p, img, w, cx, ink, "waiting for spectrum…").is_some() {
        scanlines(w, p);
        freq_grid(w, cx, ink, p, axis);
        ink.text(
            w,
            cx,
            "now ▲",
            point(p.origin.x + p.size.width - px(4.0), p.origin.y + px(3.0)),
            10.0,
            ink.c.text,
            true,
        );
    }
}

fn paint_strip(
    b: Bounds<Pixels>,
    img: Option<Arc<RenderImage>>,
    band_hz: Vec<f64>,
    ink: &Ink,
    w: &mut Window,
    cx: &mut App,
) {
    let p = plot_area(b, 66.0, 16.0);
    if paint_image_view(p, img, w, cx, ink, "waiting for bands…").is_some() {
        scanlines(w, p);
        let n = band_hz.len();
        if n > 0 {
            let step = (n / 5).max(1);
            for i in (0..n).step_by(step) {
                let y = p.origin.y + p.size.height * (1.0 - (i as f32 + 0.5) / n as f32);
                ink.text(
                    w,
                    cx,
                    &fmt_hz(band_hz[i]),
                    point(p.origin.x - px(6.0), y - px(6.0)),
                    10.0,
                    ink.c.muted,
                    true,
                );
            }
        }
        let y = p.origin.y + p.size.height + px(3.0);
        ink.text(
            w,
            cx,
            "time →",
            point(p.origin.x + p.size.width, y),
            10.0,
            ink.c.muted,
            true,
        );
    }
}

fn paint_scope(b: Bounds<Pixels>, s: Vec<f32>, rate: f64, ink: &Ink, w: &mut Window, cx: &mut App) {
    let c = ink.c;
    let p = plot_area(b, 8.0, 16.0);
    for i in 0..=8 {
        let y = p.origin.y + p.size.height * (i as f32 / 8.0);
        hline(
            w,
            p,
            y,
            alpha(c.grid_minor, if i == 4 { 0.7 } else { 0.22 }),
        );
    }
    for i in 0..=10 {
        let x = p.origin.x + p.size.width * (i as f32 / 10.0);
        vline(w, p, x, alpha(c.grid_minor, 0.22));
    }
    if s.len() < 2 {
        return;
    }
    let peak = s
        .iter()
        .fold(0f32, |m, v| if v.is_finite() { m.max(v.abs()) } else { m })
        .max(1e-6);
    let scale = 0.9 / peak;
    let cols = (f32::from(p.size.width) as usize).max(2);
    let n = s.len().min(cols * 2).min(256);
    let mid = p.origin.y + p.size.height * 0.5;
    let pts: Vec<Point<Pixels>> = s[..n]
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let v = if v.is_finite() { *v } else { 0.0 };
            point(
                p.origin.x + p.size.width * (i as f32 / (n - 1) as f32),
                mid - p.size.height * 0.5 * (v * scale),
            )
        })
        .collect();
    glow_line(w, &pts, c.lime, 1.3);
    let y = p.origin.y + p.size.height + px(3.0);
    if rate > 0.0 {
        let ms = n as f64 / rate * 1e3;
        ink.text(
            w,
            cx,
            &format!("{ms:.2} ms"),
            point(p.origin.x + p.size.width, y),
            10.0,
            c.muted,
            true,
        );
    }
    ink.text(
        w,
        cx,
        &format!("±{peak:.3}"),
        point(p.origin.x + px(2.0), y),
        10.0,
        c.muted,
        false,
    );
}

fn paint_constellation(
    b: Bounds<Pixels>,
    pts: Vec<[f32; 2]>,
    complex: bool,
    ink: &Ink,
    w: &mut Window,
    cx: &mut App,
) {
    let c = ink.c;
    let side = b.size.width.min(b.size.height - px(18.0)).max(px(10.0)) - px(8.0);
    let p = Bounds::new(
        point(
            b.origin.x + (b.size.width - side) * 0.5,
            b.origin.y + px(4.0),
        ),
        size(side, side),
    );
    for i in 0..=8 {
        let t = i as f32 / 8.0;
        let a = if i == 4 { 0.7 } else { 0.2 };
        hline(w, p, p.origin.y + side * t, alpha(c.grid_minor, a));
        vline(w, p, p.origin.x + side * t, alpha(c.grid_minor, a));
    }
    let peak = pts
        .iter()
        .flat_map(|q| q.iter())
        .fold(0f32, |m, v| if v.is_finite() { m.max(v.abs()) } else { m })
        .max(1e-6);
    let scale = 0.92 / peak;
    let n = pts.len();
    let ctr = point(p.origin.x + side * 0.5, p.origin.y + side * 0.5);
    let to_px = |q: &[f32; 2]| {
        point(
            ctr.x + side * 0.5 * q[0] * scale,
            ctr.y - side * 0.5 * q[1] * scale,
        )
    };
    if !complex {
        // Real sources: the delay-embedding curve as a neon Lissajous trace.
        let curve: Vec<Point<Pixels>> = pts[n.saturating_sub(480)..]
            .iter()
            .filter(|q| q[0].is_finite() && q[1].is_finite())
            .map(to_px)
            .collect();
        glow_line(w, &curve, c.magenta, 1.1);
        return label_constellation(b, complex, ink, w, cx);
    }
    for (i, q) in pts.iter().enumerate() {
        if !(q[0].is_finite() && q[1].is_finite()) {
            continue;
        }
        let age = i as f32 / n.max(1) as f32; // 0 = oldest
        let Point { x, y } = to_px(q);
        let s = if age > 0.9 { px(2.4) } else { px(1.6) };
        w.paint_quad(fill(
            Bounds::new(point(x - s * 0.5, y - s * 0.5), size(s, s)),
            alpha(c.magenta, 0.12 + 0.75 * age * age),
        ));
    }
    label_constellation(b, complex, ink, w, cx);
}

fn label_constellation(b: Bounds<Pixels>, complex: bool, ink: &Ink, w: &mut Window, cx: &mut App) {
    let c = ink.c;
    let label = if complex {
        "I / Q"
    } else {
        "x[n] / x[n+6] phase portrait"
    };
    ink.text(
        w,
        cx,
        label,
        point(b.origin.x + px(6.0), b.origin.y + b.size.height - px(14.0)),
        10.0,
        c.muted,
        false,
    );
}

// ---------------------------------------------------------------------------------------
// Chrome

fn chip(
    id: impl Into<SharedString>,
    label: &str,
    value: String,
    accent: Hsla,
    c: &Colors,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::ElementId::Name(id.into()))
        .flex()
        .flex_row()
        .gap_1()
        .items_center()
        .px_2()
        .h(px(22.0))
        .rounded_sm()
        .border_1()
        .border_color(alpha(accent, 0.45))
        .bg(alpha(accent, 0.06))
        .cursor_pointer()
        .hover(|s| s.bg(alpha(accent, 0.16)).border_color(accent))
        .child(div().text_color(c.muted).child(label.to_string()))
        .child(div().text_color(c.text).child(value))
}

impl Render for HertzscapeApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        self.ui_fps.tick(now);
        self.model.tick(dt);
        self.refresh_images();
        for img in self.to_drop.drain(..) {
            let _ = window.drop_image(img);
        }
        if self
            .toast
            .as_ref()
            .is_some_and(|t| t.1.elapsed() > Duration::from_secs(4))
        {
            self.toast = None;
        }
        let c = self.c;
        let ink = Ink {
            font: self.font.clone(),
            c,
        };

        // ---- top bar
        let info = self.model.info.clone();
        let src_val = match &info {
            Some(i) if !self.link.remote => format!(
                "{} · {}{}",
                self.link.label,
                fmt_hz(i.sample_rate),
                if i.complex { " IQ" } else { "" }
            ),
            _ => self.link.label.clone(),
        };
        let (state_txt, state_col) = match (self.paused, self.model.state) {
            (true, _) | (_, StreamState::Paused) => ("❚❚ PAUSED", c.amber),
            (_, StreamState::Eof) => ("■ EOF", c.muted),
            (_, StreamState::Error) => ("✕ ERROR", c.magenta),
            _ => ("▶ LIVE", c.lime),
        };
        let top =
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .h(px(40.0))
                .border_b_1()
                .border_color(alpha(c.cyan, 0.35))
                .bg(alpha(c.panel, 0.9))
                .shadow(vec![BoxShadow {
                    color: alpha(c.cyan, 0.18),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(14.0),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .mr_3()
                        .child(div().size(px(12.0)).rounded_sm().bg(c.cyan).shadow(vec![
                            BoxShadow {
                                color: alpha(c.cyan, 0.9),
                                offset: point(px(0.0), px(0.0)),
                                blur_radius: px(10.0),
                                spread_radius: px(1.0),
                                inset: false,
                            },
                        ]))
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(c.cyan)
                                .child(crate::APP_NAME.to_uppercase()),
                        ),
                )
                .child(
                    chip("src", "SRC", src_val, c.cyan, &c)
                        .on_click(cx.listener(|this, _, _, cx| this.act(Action::OpenPicker, cx))),
                )
                .child(
                    chip("fft", "FFT", self.cfg.fft_size.to_string(), c.cyan, &c)
                        .on_click(cx.listener(|this, _, _, cx| this.act(Action::FftLarger, cx))),
                )
                .child(
                    chip(
                        "win",
                        "WIN",
                        window_name(self.cfg.window).into(),
                        c.cyan,
                        &c,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.act(Action::CycleWindow, cx))),
                )
                .child(
                    chip("avg", "AVG", averaging_name(self.cfg.averaging), c.cyan, &c).on_click(
                        cx.listener(|this, _, _, cx| this.act(Action::CycleAveraging, cx)),
                    ),
                )
                .child(
                    chip("pal", "PAL", self.palette_name().to_string(), c.magenta, &c)
                        .on_click(cx.listener(|this, _, _, cx| this.act(Action::CyclePalette, cx))),
                )
                .child(
                    chip("pause", "", state_txt.into(), state_col, &c)
                        .on_click(cx.listener(|this, _, _, cx| this.act(Action::TogglePause, cx))),
                )
                .child(div().flex_1())
                .when(self.recorder.is_some(), |d| {
                    d.child(div().text_color(c.magenta).child(format!(
                        "● REC {}",
                        self.recorder.as_ref().map(|r| r.frames).unwrap_or(0)
                    )))
                })
                .child(div().text_color(c.muted).child(if self.link.remote {
                    "REMOTE · WS"
                } else {
                    "LOCAL · DSP"
                }));

        // ---- panels
        let wf_img = self.wf_img.clone();
        let strip_img = self.strip_img.clone();
        let trace = &self.model.trace;
        let axis = self.model.axis;
        let mut cells = Vec::new();
        for (i, p) in self.panels.iter_mut().enumerate() {
            let focused = i == self.focused;
            let ink = ink.clone();
            let body: gpui::AnyElement = match p.kind {
                ViewKind::Spectrum => {
                    let d = SpectrumData {
                        db: trace.db.clone(),
                        peak: trace.peak.clone(),
                        f_start: trace.f_start,
                        f_step: trace.f_step,
                        axis,
                        peaks: self.model.peaks.clone(),
                        peak_hold: self.peak_hold,
                    };
                    canvas(
                        |_, _, _| {},
                        move |b, _, w, cx| paint_spectrum(b, d, &ink, w, cx),
                    )
                    .size_full()
                    .into_any_element()
                }
                ViewKind::Waterfall => {
                    let img = wf_img.clone();
                    canvas(
                        |_, _, _| {},
                        move |b, _, w, cx| paint_waterfall(b, img, axis, &ink, w, cx),
                    )
                    .size_full()
                    .into_any_element()
                }
                ViewKind::Strip => {
                    let img = strip_img.clone();
                    let bands = self.model.band_hz.clone();
                    canvas(
                        |_, _, _| {},
                        move |b, _, w, cx| paint_strip(b, img, bands, &ink, w, cx),
                    )
                    .size_full()
                    .into_any_element()
                }
                ViewKind::Scope => {
                    let s = self.model.scope_triggered().to_vec();
                    let rate = self.model.scope_rate;
                    canvas(
                        |_, _, _| {},
                        move |b, _, w, cx| paint_scope(b, s, rate, &ink, w, cx),
                    )
                    .size_full()
                    .into_any_element()
                }
                ViewKind::Constellation => {
                    let n = self.model.iq.len();
                    let pts: Vec<[f32; 2]> = self
                        .model
                        .iq
                        .iter()
                        .skip(n.saturating_sub(4096))
                        .copied()
                        .collect();
                    let complex = self.model.iq_is_complex;
                    canvas(
                        |_, _, _| {},
                        move |b, _, w, cx| paint_constellation(b, pts, complex, &ink, w, cx),
                    )
                    .size_full()
                    .into_any_element()
                }
                ViewKind::Mesh3d | ViewKind::Tunnel => {
                    let img = p.image.clone();
                    let handle = p.mesh.as_ref().map(|m| m.size_handle());
                    let st = p.mesh.as_ref().map(|m| m.stats());
                    let shown = p.fps.rate(now);
                    canvas(
                        |_, _, _| {},
                        move |b, _, w, cx| {
                            let sf = w.scale_factor();
                            if let Some(h) = &handle {
                                h.request(
                                    (f32::from(b.size.width) * sf) as u32,
                                    (f32::from(b.size.height) * sf) as u32,
                                );
                            }
                            let waiting = match &st {
                                None => "3D disabled (--no-mesh)".to_string(),
                                Some(s) => match &s.error {
                                    Some(e) => format!("sa-render error: {e}"),
                                    None => "starting offscreen renderer…".into(),
                                },
                            };
                            if paint_image_view(b, img, w, cx, &ink, &waiting).is_some()
                                && let Some(s) = &st
                            {
                                let t = format!(
                                    "{shown:.0} fps · {}×{}{}",
                                    s.size.0,
                                    s.size.1,
                                    if s.scale < 1.0 {
                                        " · 50% fallback"
                                    } else {
                                        ""
                                    }
                                );
                                ink.text(
                                    w,
                                    cx,
                                    &t,
                                    point(
                                        b.origin.x + b.size.width - px(8.0),
                                        b.origin.y + px(6.0),
                                    ),
                                    10.0,
                                    alpha(ink.c.text, 0.75),
                                    true,
                                );
                            }
                        },
                    )
                    .size_full()
                    .into_any_element()
                }
            };
            let accent = if focused { c.magenta } else { c.cyan };
            let title_extra = match p.kind {
                ViewKind::Mesh3d => format!(" · {}", p.palette),
                ViewKind::Spectrum if self.peak_hold => " · peak hold".into(),
                _ => String::new(),
            };
            let cell = div()
                .id(gpui::ElementId::Integer(i as u64))
                .flex()
                .flex_col()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .size_full()
                .rounded_md()
                .border_1()
                .border_color(alpha(accent, if focused { 0.85 } else { 0.4 }))
                .bg(c.panel)
                .shadow(vec![BoxShadow {
                    color: alpha(accent, if focused { 0.35 } else { 0.16 }),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(if focused { 16.0 } else { 10.0 }),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .overflow_hidden()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focused = i;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .h(px(20.0))
                        .border_b_1()
                        .border_color(alpha(accent, 0.25))
                        .child(div().size(px(6.0)).bg(accent))
                        .child(div().text_size(px(11.0)).text_color(accent).child(format!(
                            "{}{}",
                            p.kind.title(),
                            title_extra
                        )))
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(c.muted)
                                .child(format!("{}", i + 1)),
                        ),
                )
                .child(div().flex_1().min_h(px(0.0)).relative().child(body));
            cells.push(cell);
        }
        // Layout: first row = first two panels (hero), following rows up to 4 panels each.
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        let n = cells.len();
        let first = n.min(2);
        let mut it = cells.into_iter();
        let hero: Vec<_> = it.by_ref().take(first).collect();
        let rest: Vec<_> = it.collect();
        let rest_rows = rest.len().div_ceil(4);
        let hero_h = if rest_rows == 0 { 1.0 } else { 0.56 };
        let hero_w = [0.58, 0.42];
        let mut hero_row = div().flex().flex_row().gap_2().w_full().h(relative(hero_h));
        let hero_n = hero.len();
        for (k, cell) in hero.into_iter().enumerate() {
            let wv = if hero_n == 1 { 1.0 } else { hero_w[k] };
            hero_row = hero_row.child(div().h_full().w(relative(wv)).min_w(px(0.0)).child(cell));
        }
        rows.push(hero_row.into_any_element());
        let mut rest_it = rest.into_iter();
        for _ in 0..rest_rows {
            let chunk: Vec<_> = rest_it.by_ref().take(4).collect();
            let k = chunk.len() as f32;
            let mut row = div()
                .flex()
                .flex_row()
                .gap_2()
                .w_full()
                .h(relative((1.0 - hero_h) / rest_rows as f32));
            for cell in chunk {
                row = row.child(
                    div()
                        .h_full()
                        .w(relative(1.0 / k))
                        .min_w(px(0.0))
                        .child(cell),
                );
            }
            rows.push(row.into_any_element());
        }
        let grid = div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .children(rows);

        // ---- status bar
        let drops = self
            .link
            .counters
            .dropped
            .load(std::sync::atomic::Ordering::Relaxed);
        let mesh_fps = self
            .panels
            .iter_mut()
            .filter(|p| p.mesh.is_some())
            .map(|p| p.fps.rate(now))
            .fold(None, |a: Option<f32>, v| Some(a.map_or(v, |a| a.min(v))));
        let stat = |k: &str, v: String, col: Hsla| {
            div()
                .flex()
                .flex_row()
                .gap_1()
                .child(div().text_color(c.muted).child(k.to_string()))
                .child(div().text_color(col).child(v))
        };
        let total_drops = drops + self.model.stats.seq_gaps;
        let status = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_4()
            .px_3()
            .h(px(24.0))
            .border_t_1()
            .border_color(alpha(c.cyan, 0.3))
            .bg(alpha(c.panel, 0.9))
            .text_size(px(11.0))
            .child(stat(
                "UI",
                format!("{:.0} fps", self.ui_fps.rate(now)),
                c.text,
            ))
            .child(stat(
                "IN",
                format!("{:.0} frames/s", self.model.fps_in.rate(now)),
                c.text,
            ))
            .child(stat(
                "DROPS",
                format!("{total_drops}"),
                if total_drops == 0 { c.lime } else { c.amber },
            ))
            .when_some(mesh_fps, |d, f| {
                d.child(stat(
                    "3D",
                    format!("{f:.0} fps"),
                    if f >= 30.0 { c.lime } else { c.amber },
                ))
            })
            .child(stat("FRAMES", self.model.stats.frames.to_string(), c.text))
            .when(self.model.stats.overload, |d| {
                d.child(div().text_color(c.magenta).child("OVERLOAD"))
            })
            .child(div().flex_1())
            .child(div().text_color(alpha(c.muted, 0.8)).child(KEY_HINTS));

        let mut root = div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .bg(c.bg)
            .font_family(self.font.clone())
            .text_size(px(12.0))
            .text_color(c.text)
            .child(top)
            .child(grid)
            .child(status);

        if let Some(pk) = &self.picker {
            let mut list = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .w(px(460.0))
                .rounded_md()
                .border_1()
                .border_color(c.magenta)
                .bg(c.panel)
                .shadow(vec![BoxShadow {
                    color: alpha(c.magenta, 0.4),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(24.0),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .child(
                    div()
                        .text_color(c.magenta)
                        .mb_1()
                        .child("OPEN SOURCE  (↑ ↓ enter · esc)"),
                );
            for (i, item) in pk.items.iter().enumerate() {
                let sel = i == pk.sel;
                list = list.child(
                    div()
                        .id(gpui::ElementId::Integer(1000 + i as u64))
                        .px_2()
                        .py(px(2.0))
                        .rounded_sm()
                        .cursor_pointer()
                        .when(sel, |d| d.bg(alpha(c.magenta, 0.2)).text_color(c.text))
                        .when(!sel, |d| d.text_color(c.muted))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = &mut this.picker {
                                p.sel = i;
                            }
                            this.act(Action::Enter, cx);
                        }))
                        .child(item.clone()),
                );
            }
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(alpha(c.bg, 0.6))
                    .child(list),
            );
        }
        if let Some((msg, _, err)) = &self.toast {
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(32.0))
                    .right(px(12.0))
                    .px_3()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(if *err { c.magenta } else { c.cyan })
                    .bg(c.panel)
                    .text_color(c.text)
                    .child(msg.clone()),
            );
        }
        root
    }
}

/// Run the windowed app. Returns when the window closes.
pub fn run(args: Args, link: DataLink) {
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(args.width), px(args.height)), cx);
        let opts = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some(format!("{} — {}", crate::APP_NAME, link.label).into()),
                ..Default::default()
            }),
            app_id: Some("hertzscape-gpui".into()),
            // Keep animating when unfocused (live analyzer next to other windows).
            inactive_frame_interval: None,
            low_power_frame_interval: None,
            ..Default::default()
        };
        let mut slot = Some((args, link));
        let res = cx.open_window(opts, |window, cx| {
            let (args, link) = slot.take().expect("window built once");
            cx.new(|cx| HertzscapeApp::new(args, link, window, cx))
        });
        if let Err(e) = res {
            eprintln!("{}: cannot open window: {e}", crate::APP_NAME);
            cx.quit();
            return;
        }
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g01_cycles_and_names() {
        let mut w = FftWindow::Hann;
        for _ in 0..6 {
            w = next_window(w);
        }
        assert_eq!(w, FftWindow::Hann, "window cycle has period 6");
        let mut a = Averaging::None;
        for _ in 0..4 {
            a = next_averaging(a);
        }
        assert_eq!(a, Averaging::None);
        assert_eq!(
            averaging_name(Averaging::Exponential { alpha: 0.3 }),
            "exp 0.30"
        );
        assert_eq!(window_name(FftWindow::BlackmanHarris), "blackman-harris");
    }

    #[test]
    fn g01_font_fallback() {
        assert_eq!(
            pick_font(&["JetBrains Mono".into()]),
            SharedString::from("JetBrains Mono")
        );
        assert_eq!(
            pick_font(&["Liberation Mono".into(), "DejaVu Sans Mono".into()]),
            SharedString::from("DejaVu Sans Mono")
        );
        assert_eq!(pick_font(&[]), SharedString::from("monospace"));
    }
}

#[cfg(test)]
mod label_tests {
    use super::layout_labels;

    #[test]
    fn g01_peak_labels_never_overlap() {
        // Four peaks close together at the same height (the multitone case).
        let marks = [
            (100.0, 200.0, 90.0),
            (120.0, 200.0, 90.0),
            (140.0, 201.0, 90.0),
            (160.0, 199.0, 90.0),
        ];
        let placed = layout_labels(&marks, 0.0, 1000.0, 0.0);
        let line = super::LABEL_SIZE * 1.4;
        for i in 0..placed.len() {
            for j in 0..i {
                let (a, b) = (placed[i], placed[j]);
                let xo = a.0 < b.0 + marks[j].2 && b.0 < a.0 + marks[i].2;
                assert!(!(xo && (a.1 - b.1).abs() < line - 0.01), "{placed:?}");
            }
        }
        // Clamped inside the plot.
        let p = layout_labels(&[(995.0, 50.0, 80.0), (2.0, 5.0, 80.0)], 0.0, 1000.0, 10.0);
        assert!(p[0].0 + 80.0 <= 1000.0 && p[1].1 >= 10.0);
    }
}
