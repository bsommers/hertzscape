//! The iced application: top bar, pane grid of views, status bar, keyboard map.

use crate::cli::Args;
use crate::data::{self, Command, CommandTx, DataEvent, SessionCfg};
use crate::gpu3d::{Feed, View3d};
use crate::keymap::{self, Action};
use crate::model::{Model, RateMeter, Rgba, ViewKind};
use crate::style::{self, alpha, colors};
use crate::views;
use iced::keyboard;
use iced::widget::{
    button, canvas, column, container, image, pane_grid, pick_list, row, shader, space, stack,
    text, text_input,
};
use iced::{Element, Fill, Font, Length, Subscription, Task, window};
use sa_core::{AnalyzerConfig, Averaging, SourceInfo, Window};
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SOURCE_INPUT_ID: &str = "source-input";

/// One entry of the source picker (surfaces.md "List sources/devices").
#[derive(Clone, Debug, PartialEq)]
pub struct SourceChoice(pub SourceInfo);

impl fmt::Display for SourceChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let i = &self.0;
        let shape = if i.complex {
            "iq".to_string()
        } else {
            format!("{}ch", i.channels)
        };
        write!(f, "{} · {:?} · {shape}", i.id, i.kind)
    }
}
pub const FFT_SIZES: [u32; 8] = [256, 512, 1024, 2048, 4096, 8192, 16384, 32768];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WinChoice(pub Window);

pub const WINDOWS: [WinChoice; 6] = [
    WinChoice(Window::Hann),
    WinChoice(Window::Hamming),
    WinChoice(Window::Blackman),
    WinChoice(Window::BlackmanHarris),
    WinChoice(Window::FlatTop),
    WinChoice(Window::Rect),
];

impl fmt::Display for WinChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            Window::Rect => "rect",
            Window::Hann => "hann",
            Window::Hamming => "hamming",
            Window::Blackman => "blackman",
            Window::BlackmanHarris => "b-harris",
            Window::FlatTop => "flattop",
            Window::Kaiser { .. } => "kaiser",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AvgChoice(pub Averaging);

pub const AVERAGING: [AvgChoice; 4] = [
    AvgChoice(Averaging::Exponential { alpha: 0.3 }),
    AvgChoice(Averaging::None),
    AvgChoice(Averaging::MaxDecay { db_per_s: 20.0 }),
    AvgChoice(Averaging::PeakHold),
];

impl fmt::Display for AvgChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Averaging::None => f.write_str("avg off"),
            Averaging::Exponential { alpha } => write!(f, "exp {alpha}"),
            Averaging::PeakHold => f.write_str("peak hold"),
            Averaging::MaxDecay { db_per_s } => write!(f, "decay {db_per_s}dB/s"),
        }
    }
}

/// Next element after `cur` in `list` (wrapping); the first if `cur` is absent.
pub fn cycle<T: PartialEq + Copy>(list: &[T], cur: T) -> T {
    let i = list.iter().position(|x| *x == cur).map_or(0, |i| i + 1);
    list[i % list.len()]
}

/// FFT size one step up/down within `FFT_SIZES`.
pub fn step_fft(cur: u32, up: bool) -> u32 {
    let i = FFT_SIZES
        .iter()
        .position(|s| *s >= cur)
        .unwrap_or(FFT_SIZES.len() - 1);
    let j = if up {
        (i + 1).min(FFT_SIZES.len() - 1)
    } else {
        i.saturating_sub(1)
    };
    FFT_SIZES[j]
}

#[derive(Clone, Debug)]
pub struct Pane {
    pub id: u64,
    pub kind: ViewKind,
}

#[derive(Debug, Clone)]
pub enum Message {
    Data(DataEvent),
    Key(keyboard::Event),
    Act(Action),
    Tick(Instant),
    /// Wall-clock timer (keeps running when the compositor throttles redraws).
    Timer(Instant),
    PaneClicked(pane_grid::Pane),
    PaneResized(pane_grid::ResizeEvent),
    PaneDragged(pane_grid::DragEvent),
    ClosePane(pane_grid::Pane),
    SourceInput(String),
    OpenSource,
    /// Picked from the source list: open it.
    PickSource(SourceChoice),
    Fft(u32),
    Win(WinChoice),
    Avg(AvgChoice),
    Palette(String),
    Shot(window::Screenshot, PathBuf, bool),
}

#[derive(Default)]
struct Images {
    version: u64,
    waterfall: Option<image::Handle>,
    strip: Option<image::Handle>,
    constellation: Option<image::Handle>,
}

fn handle(img: Rgba) -> Option<image::Handle> {
    (!img.is_empty()).then(|| image::Handle::from_rgba(img.width, img.height, img.pixels))
}

pub struct App {
    args: Args,
    cmd: Option<CommandTx>,
    pub model: Model,
    panes: pane_grid::State<Pane>,
    focus: Option<pane_grid::Pane>,
    next_id: u64,
    feeds: HashMap<u64, Arc<Feed>>,
    cfg: AnalyzerConfig,
    palette: String,
    palettes: Vec<String>,
    paused: bool,
    source: Option<SourceInfo>,
    source_input: String,
    /// Known sources for the picker (from the session's `ListSources`).
    sources: Vec<SourceChoice>,
    /// A raw recording is running (state reported by the session).
    recording: bool,
    conn: String,
    notice: Option<(String, Instant)>,
    ui_fps: RateMeter,
    images: Images,
    started: Instant,
    shot_taken: bool,
}

impl App {
    pub fn new(args: Args) -> (Self, Task<Message>) {
        let palette = args.palette.clone();
        let zoom = args.zoom;
        let source_input = match &args.session {
            SessionCfg::Local { uri, .. } => uri.clone(),
            SessionCfg::Ws { source, .. } => source.clone().unwrap_or_default(),
        };
        let conn = match &args.session {
            SessionCfg::Local { .. } => "local".to_string(),
            SessionCfg::Ws { url, .. } => format!("connecting {url}"),
        };
        let mut app = Self {
            model: Model::new(&palette),
            palettes: sa_shaders::palette_names(),
            palette,
            args,
            cmd: None,
            focus: None,
            next_id: 1,
            feeds: HashMap::new(),
            cfg: AnalyzerConfig {
                zoom,
                ..data::default_config()
            },
            paused: false,
            source: None,
            source_input,
            sources: Vec::new(),
            recording: false,
            conn,
            notice: None,
            ui_fps: RateMeter::default(),
            images: Images::default(),
            started: Instant::now(),
            shot_taken: false,
            // Replaced by `default_layout` below.
            panes: pane_grid::State::new(Pane {
                id: 0,
                kind: ViewKind::Spectrum,
            })
            .0,
        };
        app.default_layout();
        (app, Task::none())
    }

    fn new_pane(&mut self, kind: ViewKind) -> Pane {
        let id = self.next_id;
        self.next_id += 1;
        if kind.is_3d() {
            self.feeds.insert(id, Arc::new(Feed::default()));
        }
        Pane { id, kind }
    }

    fn default_layout(&mut self) {
        use pane_grid::Axis::{Horizontal, Vertical};
        let first = self.new_pane(ViewKind::Spectrum);
        let (mut panes, spec) = pane_grid::State::new(first);
        let wf = self.new_pane(ViewKind::Waterfall);
        let mesh = self.new_pane(ViewKind::Mesh3d);
        let strip = self.new_pane(ViewKind::Strip);
        let scope = self.new_pane(ViewKind::Scope);
        if let Some((bottom, s)) = panes.split(Horizontal, spec, wf) {
            panes.resize(s, 0.55);
            if let Some((_, s2)) = panes.split(Vertical, spec, mesh) {
                panes.resize(s2, 0.5);
            }
            if let Some((strip_p, s3)) = panes.split(Vertical, bottom, strip) {
                panes.resize(s3, 0.45);
                if let Some((_, s4)) = panes.split(Vertical, strip_p, scope) {
                    panes.resize(s4, 0.5);
                }
            }
        }
        self.focus = Some(spec);
        self.panes = panes;
    }

    pub fn title(&self) -> String {
        match &self.source {
            Some(s) => format!("{} — {}", crate::APP_NAME, s.id),
            None => crate::APP_NAME.to_string(),
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            Subscription::run_with(self.args.session.clone(), data::session).map(Message::Data),
            keyboard::listen().map(Message::Key),
        ];
        // Redraw ticks drive the 3D animation, image refresh and the fps meter.
        subs.push(window::frames().map(Message::Tick));
        if self.args.screenshot.is_some() || self.args.exit_after.is_some() {
            subs.push(iced::time::every(Duration::from_millis(200)).map(Message::Timer));
        }
        Subscription::batch(subs)
    }

    fn send(&mut self, c: Command) {
        if let Some(tx) = &self.cmd
            && tx.unbounded_send(c).is_err()
        {
            self.cmd = None;
        }
    }

    fn notify(&mut self, s: impl Into<String>) {
        self.notice = Some((s.into(), Instant::now()));
    }

    fn configure(&mut self, cfg: AnalyzerConfig, reset: bool) {
        if cfg.validate().is_err() {
            return;
        }
        self.cfg = cfg;
        if reset {
            self.model.reset();
        }
        self.send(Command::Configure(self.cfg.clone()));
    }

    fn ingest(&mut self, f: Arc<sa_core::SpectrumFrame>) {
        if f.kind == sa_core::FrameKind::PowerDb || f.kind == sa_core::FrameKind::BandsDb {
            for feed in self.feeds.values() {
                feed.push(f.clone());
            }
        }
        self.model.ingest(&f, Instant::now());
    }

    fn add_view(&mut self, kind: ViewKind) {
        let pane = self.new_pane(kind);
        let target = self
            .focus
            .filter(|p| self.panes.get(*p).is_some())
            .or_else(|| self.panes.iter().next().map(|(p, _)| *p));
        let Some(target) = target else { return };
        let axis = if self.panes.len() % 2 == 0 {
            pane_grid::Axis::Horizontal
        } else {
            pane_grid::Axis::Vertical
        };
        if let Some((p, _)) = self.panes.split(axis, target, pane) {
            self.focus = Some(p);
        }
    }

    fn close(&mut self, p: pane_grid::Pane) {
        if let Some((pane, sibling)) = self.panes.close(p) {
            self.feeds.remove(&pane.id);
            self.focus = Some(sibling);
        }
    }

    fn refresh_images(&mut self) {
        if self.images.version == self.model.version {
            return;
        }
        self.images.version = self.model.version;
        let kinds: Vec<ViewKind> = self.panes.iter().map(|(_, p)| p.kind).collect();
        let has = |k| kinds.contains(&k);
        self.images.waterfall = has(ViewKind::Waterfall)
            .then(|| handle(self.model.waterfall_image()))
            .flatten();
        self.images.strip = has(ViewKind::Strip)
            .then(|| handle(self.model.strip_image()))
            .flatten();
        self.images.constellation = has(ViewKind::Constellation)
            .then(|| handle(self.model.constellation_image()))
            .flatten();
    }

    fn act(&mut self, a: Action) -> Task<Message> {
        match a {
            Action::TogglePause => {
                self.paused = !self.paused;
                self.send(if self.paused {
                    Command::Pause
                } else {
                    Command::Resume
                });
            }
            Action::ZoomIn | Action::ZoomOut => {
                let Some(info) = &self.source else {
                    return Task::none();
                };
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
                    let mut c = self.cfg.clone();
                    c.zoom = zoom;
                    self.notify(match zoom {
                        Some(z) => format!(
                            "zoom {} ± {}",
                            views::fmt_hz_step(z.center_hz, z.span_hz / 100.0),
                            views::fmt_hz(z.span_hz / 2.0)
                        ),
                        None => "zoom off (full band)".into(),
                    });
                    self.configure(c, true);
                }
            }
            Action::AddView(k) => self.add_view(k),
            Action::RemoveView => {
                if let Some(p) = self.focus {
                    self.close(p);
                }
            }
            Action::FftSmaller | Action::FftLarger => {
                let mut c = self.cfg.clone();
                c.fft_size = step_fft(c.fft_size, a == Action::FftLarger);
                self.configure(c, true);
            }
            Action::CycleWindow => {
                let mut c = self.cfg.clone();
                c.window = cycle(&WINDOWS, WinChoice(c.window)).0;
                self.configure(c, false);
            }
            Action::CycleAveraging => {
                let mut c = self.cfg.clone();
                c.averaging = cycle(&AVERAGING, AvgChoice(c.averaging)).0;
                self.configure(c, false);
            }
            Action::CyclePalette => {
                let i = self
                    .palettes
                    .iter()
                    .position(|p| *p == self.palette)
                    .map_or(0, |i| i + 1);
                if let Some(p) = self.palettes.get(i % self.palettes.len().max(1)).cloned() {
                    return self.update(Message::Palette(p));
                }
            }
            Action::Snapshot => return self.snapshot(),
            Action::ToggleRecord => {
                if self.source.is_none() {
                    self.notify("record: no source open");
                } else {
                    self.send(Command::Record(!self.recording));
                }
            }
            Action::OpenSource => return iced::widget::operation::focus(SOURCE_INPUT_ID),
            Action::Seek(dt) => {
                let seekable = self.source.as_ref().is_some_and(|s| s.seekable);
                if seekable {
                    self.send(Command::Seek((self.model.t_s + dt).max(0.0)));
                } else {
                    self.notify("source is not seekable");
                }
            }
        }
        Task::none()
    }

    /// `s`: spectrum CSV + window PNG next to the working directory.
    fn snapshot(&mut self) -> Task<Message> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let base = format!("{}-snapshot-{stamp}", crate::BIN_NAME);
        if let Some(t) = &self.model.spectrum {
            let mut csv = String::from("hz,db\n");
            for (i, v) in t.db.iter().enumerate() {
                csv.push_str(&format!("{},{v}\n", t.f_start + t.f_step * i as f64));
            }
            if let Err(e) = std::fs::write(format!("{base}.csv"), csv) {
                self.notify(format!("snapshot csv: {e}"));
            }
        }
        screenshot_task(PathBuf::from(format!("{base}.png")), false)
    }

    pub fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Data(ev) => match ev {
                DataEvent::Ready(tx) => {
                    self.cmd = Some(tx);
                    // Apply UI state to a (re)started session.
                    self.send(Command::Configure(self.cfg.clone()));
                    if self.paused {
                        self.send(Command::Pause);
                    }
                    self.send(Command::ListSources);
                }
                DataEvent::Connected(s) => self.conn = format!("online · {s}"),
                DataEvent::Opened(info, ids) => {
                    self.model.reset();
                    self.model.stream_id = ids.first().copied().unwrap_or(0);
                    self.source_input = info.id.clone();
                    let bands = Some(data::bands_for(info.complex));
                    // IQ sources get a constellation pane if none is open.
                    if info.complex
                        && !self
                            .panes
                            .iter()
                            .any(|(_, p)| p.kind == ViewKind::Constellation)
                    {
                        let focus = self.focus;
                        self.add_view(ViewKind::Constellation);
                        self.focus = focus.or(self.focus);
                    }
                    // A zoom that does not fit this source would make every later configure fail.
                    let bad_zoom = self.cfg.zoom.and_then(|z| {
                        z.validate_for_source(info.sample_rate, info.center_hz, info.complex)
                            .err()
                    });
                    self.source = Some(info);
                    if self.cfg.bands != bands || bad_zoom.is_some() {
                        let mut c = self.cfg.clone();
                        c.bands = bands;
                        if let Some(e) = bad_zoom {
                            c.zoom = None;
                            self.notify(format!("zoom off: {e}"));
                        }
                        self.configure(c, false);
                    }
                }
                DataEvent::Frame(f) => {
                    if !self.paused {
                        self.ingest(f);
                    }
                }
                DataEvent::Dropped(n) => self.model.add_drops(n),
                DataEvent::Status(s) => {
                    if matches!(self.args.session, SessionCfg::Local { .. }) {
                        self.conn = s;
                    } else {
                        self.notify(s);
                    }
                }
                DataEvent::Error(e) => self.notify(e),
                DataEvent::Disconnected { reason, retry_in } => {
                    self.conn =
                        format!("offline · retry {:.1}s · {reason}", retry_in.as_secs_f32());
                }
                DataEvent::Eof => self.notify("end of source"),
                DataEvent::Sources(items) => {
                    self.sources = items.into_iter().map(SourceChoice).collect();
                }
                DataEvent::Recording { active, detail } => {
                    self.recording = active;
                    self.notify(if active {
                        format!("recording {detail}")
                    } else {
                        format!("recorded {detail}")
                    });
                }
            },
            Message::Key(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                if let Some(a) = keymap::action_for(&key, modifiers) {
                    return self.act(a);
                }
            }
            Message::Key(_) => {}
            Message::Act(a) => return self.act(a),
            Message::Tick(now) => {
                self.ui_fps.tick(now);
                self.refresh_images();
            }
            Message::Timer(now) => {
                let up = now.saturating_duration_since(self.started);
                if let Some(path) = self.args.screenshot.clone()
                    && !self.shot_taken
                    && up >= self.args.screenshot_after
                {
                    self.shot_taken = true;
                    self.refresh_images();
                    return screenshot_task(path, true);
                }
                if self.args.exit_after.is_some_and(|d| up >= d) {
                    return iced::exit();
                }
            }
            Message::PaneClicked(p) => self.focus = Some(p),
            Message::PaneResized(pane_grid::ResizeEvent { split, ratio }) => {
                self.panes.resize(split, ratio)
            }
            Message::PaneDragged(pane_grid::DragEvent::Dropped { pane, target }) => {
                self.panes.drop(pane, target)
            }
            Message::PaneDragged(_) => {}
            Message::ClosePane(p) => self.close(p),
            Message::SourceInput(s) => self.source_input = s,
            Message::PickSource(c) => {
                self.source_input = c.0.id.clone();
                self.send(Command::Open(c.0.id));
            }
            Message::OpenSource => {
                let uri = self.source_input.trim().to_string();
                if !uri.is_empty() {
                    self.send(Command::Open(uri));
                }
            }
            Message::Fft(n) => {
                let mut c = self.cfg.clone();
                c.fft_size = n;
                self.configure(c, true);
            }
            Message::Win(w) => {
                let mut c = self.cfg.clone();
                c.window = w.0;
                self.configure(c, false);
            }
            Message::Avg(a) => {
                let mut c = self.cfg.clone();
                c.averaging = a.0;
                self.configure(c, false);
            }
            Message::Palette(p) => {
                self.model.set_palette(&p);
                self.palette = p;
            }
            Message::Shot(shot, path, exit) => {
                match save_png(&path, &shot) {
                    Ok(()) => self.notify(format!("saved {}", path.display())),
                    Err(e) => self.notify(format!("screenshot: {e}")),
                }
                if exit {
                    return iced::exit();
                }
            }
        }
        Task::none()
    }

    fn top_bar(&self) -> Element<'_, Message> {
        let c = colors();
        let logo = text(crate::APP_NAME.to_uppercase())
            .size(16)
            .color(c.cyan)
            .font(Font {
                weight: iced::font::Weight::Bold,
                ..Font::MONOSPACE
            });
        let src = text_input("source URI (o)", &self.source_input)
            .id(SOURCE_INPUT_ID)
            .on_input(Message::SourceInput)
            .on_submit(Message::OpenSource)
            .size(12)
            .padding([4, 8])
            .width(Length::FillPortion(3))
            .style(style::input);
        let open = button(text("OPEN").size(11))
            .on_press(Message::OpenSource)
            .padding([4, 10])
            .style(style::neon_button(c.cyan));
        let picker = pick_list(
            self.sources.clone(),
            None::<SourceChoice>,
            Message::PickSource,
        )
        .placeholder("sources")
        .text_size(12)
        .padding([3, 6])
        .style(style::pick);
        let rec = button(
            text(if self.recording {
                "■ STOP"
            } else {
                "● REC"
            })
            .size(11),
        )
        .on_press(Message::Act(Action::ToggleRecord))
        .padding([4, 10])
        .style(style::neon_button(if self.recording {
            c.magenta
        } else {
            c.amber
        }));
        let lbl = |s: &'static str| text(s).size(10).color(c.muted);
        let fft = pick_list(FFT_SIZES, Some(self.cfg.fft_size), Message::Fft)
            .text_size(12)
            .padding([3, 6])
            .style(style::pick);
        let win = pick_list(WINDOWS, Some(WinChoice(self.cfg.window)), Message::Win)
            .text_size(12)
            .padding([3, 6])
            .style(style::pick);
        let avg = pick_list(AVERAGING, Some(AvgChoice(self.cfg.averaging)), Message::Avg)
            .text_size(12)
            .padding([3, 6])
            .style(style::pick);
        let pal = pick_list(
            self.palettes.clone(),
            Some(self.palette.clone()),
            Message::Palette,
        )
        .text_size(12)
        .padding([3, 6])
        .style(style::pick);
        let pause = button(
            text(if self.paused {
                "▶ RESUME"
            } else {
                "❚❚ PAUSE"
            })
            .size(11),
        )
        .on_press(Message::Act(Action::TogglePause))
        .padding([4, 10])
        .style(style::neon_button(if self.paused {
            c.amber
        } else {
            c.magenta
        }));
        container(
            row![
                logo,
                space::horizontal().width(12),
                src,
                open,
                picker,
                space::horizontal().width(8),
                lbl("FFT"),
                fft,
                lbl("WIN"),
                win,
                lbl("AVG"),
                avg,
                lbl("PAL"),
                pal,
                pause,
                rec,
            ]
            .spacing(8)
            .align_y(iced::Center),
        )
        .padding([6, 10])
        .width(Fill)
        .style(style::bar)
        .into()
    }

    fn status_bar(&self) -> Element<'_, Message> {
        let c = colors();
        let s = &self.model.stats;
        let src = match &self.source {
            Some(i) => format!(
                "{} · {} · {}{}",
                i.id,
                views::fmt_hz(i.sample_rate).replace("Hz", "S/s"),
                if i.complex { "IQ" } else { "real" },
                if i.center_hz != 0.0 {
                    format!(" @ {}", views::fmt_hz(i.center_hz))
                } else {
                    String::new()
                }
            ),
            None => "no source".into(),
        };
        let res = self
            .model
            .spectrum
            .as_ref()
            .map(|t| {
                format!(
                    "{} bins · Δf {}",
                    t.db.len(),
                    views::fmt_hz_step(t.f_step, t.f_step / 100.0)
                )
            })
            .unwrap_or_default();
        let notice = self
            .notice
            .as_ref()
            .filter(|(_, t)| t.elapsed() < Duration::from_secs(6))
            .map(|(m, _)| m.clone())
            .unwrap_or_else(|| keymap::HELP.to_string());
        let item = |label: &'static str, v: String, col| {
            row![
                text(label).size(10).color(c.muted),
                text(v).size(11).color(col)
            ]
            .spacing(4)
        };
        container(
            row![
                item("UI", format!("{:.0} fps", self.ui_fps.rate()), c.cyan),
                item("IN", format!("{:.1} f/s", s.frame_rate.rate()), c.cyan),
                item(
                    "DROP",
                    s.drops.to_string(),
                    if s.drops > 0 { c.magenta } else { c.lime }
                ),
                item("SRC", src, c.text),
                text(res).size(11).color(c.muted),
                text(self.conn.clone())
                    .size(11)
                    .color(if self.conn.starts_with("offline") {
                        c.magenta
                    } else {
                        c.lime
                    }),
                space::horizontal(),
                text(notice)
                    .size(10)
                    .color(alpha(c.amber, 0.9))
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(18)
            .align_y(iced::Center),
        )
        .padding([4, 10])
        .width(Fill)
        .style(style::bar)
        .into()
    }

    fn pane_body(&self, pane: &Pane) -> Element<'_, Message> {
        let m = &self.model;
        let img = |h: &Option<image::Handle>, fit: iced::ContentFit| -> Element<'_, Message> {
            match h {
                Some(h) => image(h.clone())
                    .width(Fill)
                    .height(Fill)
                    .content_fit(fit)
                    .filter_method(image::FilterMethod::Linear)
                    .into(),
                None => space::horizontal().into(),
            }
        };
        match pane.kind {
            ViewKind::Spectrum => canvas(views::SpectrumView { model: m })
                .width(Fill)
                .height(Fill)
                .into(),
            ViewKind::Scope => canvas(views::ScopeView { model: m })
                .width(Fill)
                .height(Fill)
                .into(),
            ViewKind::Waterfall => stack![
                container(img(&self.images.waterfall, iced::ContentFit::Fill))
                    .padding(views::image_padding()),
                canvas(views::FreqOverlay { model: m })
                    .width(Fill)
                    .height(Fill),
            ]
            .into(),
            ViewKind::Strip => container(img(&self.images.strip, iced::ContentFit::Fill))
                .padding([6, 8])
                .into(),
            ViewKind::Constellation => stack![
                canvas(views::PolarGrid { has_iq: m.iq_seen })
                    .width(Fill)
                    .height(Fill),
                img(&self.images.constellation, iced::ContentFit::Contain),
            ]
            .into(),
            ViewKind::Mesh3d | ViewKind::Tunnel => {
                let feed = self.feeds.get(&pane.id).cloned().unwrap_or_default();
                let mut v = View3d::new(pane.id, pane.kind, m.stream_id, &self.palette, feed);
                v.db_range = m.db_range;
                shader(v).width(Fill).height(Fill).into()
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let c = colors();
        let grid = pane_grid(&self.panes, |id, pane, _max| {
            let focused = self.focus == Some(id);
            let title = row![
                text("◆")
                    .size(10)
                    .color(if focused { c.magenta } else { c.muted }),
                text(pane.kind.label()).size(11),
                space::horizontal(),
                button(text("✕").size(11))
                    .on_press(Message::ClosePane(id))
                    .padding([0, 4])
                    .style(style::ghost_button),
            ]
            .spacing(6)
            .align_y(iced::Center);
            pane_grid::Content::new(container(self.pane_body(pane)).padding(2))
                .title_bar(
                    pane_grid::TitleBar::new(title)
                        .padding([3, 8])
                        .style(style::title_bar(focused)),
                )
                .style(style::pane(focused))
        })
        .spacing(8)
        .on_click(Message::PaneClicked)
        .on_drag(Message::PaneDragged)
        .on_resize(8, Message::PaneResized);
        column![
            self.top_bar(),
            container(grid).padding(8).width(Fill).height(Fill),
            self.status_bar()
        ]
        .into()
    }
}

fn screenshot_task(path: PathBuf, exit: bool) -> Task<Message> {
    window::latest()
        .and_then(window::screenshot)
        .map(move |s| Message::Shot(s, path.clone(), exit))
}

pub fn save_png(path: &std::path::Path, shot: &window::Screenshot) -> Result<(), String> {
    write_png(path, shot.size.width, shot.size.height, &shot.rgba)
}

pub fn write_png(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    // Screenshots carry alpha from the surface; force opaque.
    let opaque: Vec<u8> = rgba
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    wr.write_image_data(&opaque).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c01_fft_steps_and_cycles() {
        assert_eq!(step_fft(4096, true), 8192);
        assert_eq!(step_fft(4096, false), 2048);
        assert_eq!(step_fft(256, false), 256);
        assert_eq!(step_fft(32768, true), 32768);
        assert_eq!(step_fft(3000, true), 8192);
        assert_eq!(cycle(&WINDOWS, WINDOWS[0]), WINDOWS[1]);
        assert_eq!(cycle(&WINDOWS, WINDOWS[5]), WINDOWS[0]);
        assert_eq!(
            cycle(&WINDOWS, WinChoice(Window::Kaiser { beta: 1.0 })),
            WINDOWS[0]
        );
        for a in AVERAGING {
            let c = AnalyzerConfig {
                averaging: a.0,
                ..AnalyzerConfig::default()
            };
            assert!(c.validate().is_ok(), "{a}");
        }
        for n in FFT_SIZES {
            let c = AnalyzerConfig {
                fft_size: n,
                ..AnalyzerConfig::default()
            };
            assert!(c.validate().is_ok());
        }
    }

    fn app() -> (App, futures::channel::mpsc::UnboundedReceiver<Command>) {
        let args =
            crate::cli::parse(["--source".to_string(), "gen:sine".to_string()]).expect("args");
        let (mut app, _) = App::new(args);
        let (tx, rx) = futures::channel::mpsc::unbounded();
        let _ = app.update(Message::Data(DataEvent::Ready(tx)));
        (app, rx)
    }

    // cap:zoom
    #[test]
    fn x01_zoom_flag_sends_configure() {
        let args = crate::cli::parse(["--zoom".to_string(), "1k:2k".to_string()]).expect("args");
        let zoom = args.zoom;
        let (mut app, _) = App::new(args);
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let _ = app.update(Message::Data(DataEvent::Ready(tx)));
        assert!(zoom.is_some());
        assert!(matches!(&sent(&mut rx)[..], [Command::Configure(c), ..] if c.zoom == zoom));
    }

    // cap:zoom
    #[test]
    fn x01_zoom_outside_source_band_is_dropped() {
        let args = crate::cli::parse(["--zoom".to_string(), "100M:1k".to_string()]).expect("args");
        let (mut app, _) = App::new(args);
        let info = SourceInfo {
            id: "gen:sine".into(),
            kind: sa_core::SourceKind::Generator,
            sample_rate: 48_000.0,
            center_hz: 0.0,
            channels: 1,
            complex: false,
            seekable: false,
            duration_s: None,
        };
        let _ = app.update(Message::Data(DataEvent::Opened(info, vec![0])));
        assert_eq!(app.cfg.zoom, None);
    }

    fn sent(rx: &mut futures::channel::mpsc::UnboundedReceiver<Command>) -> Vec<Command> {
        let mut v = Vec::new();
        while let Ok(c) = rx.try_recv() {
            v.push(c);
        }
        v
    }

    fn kinds(app: &App) -> Vec<ViewKind> {
        app.panes.iter().map(|(_, p)| p.kind).collect()
    }

    // cap:configure
    #[test]
    fn x01_iced_panel_pick_lists_send_configure() {
        let (mut app, mut rx) = app();
        assert!(matches!(
            sent(&mut rx)[..],
            [Command::Configure(_), Command::ListSources]
        ));
        let _ = app.update(Message::Fft(1024));
        assert!(
            matches!(&sent(&mut rx)[..], [Command::Configure(c)] if c.fft_size == 1024),
            "fft pick list"
        );
        let _ = app.update(Message::Win(WINDOWS[2]));
        assert!(matches!(&sent(&mut rx)[..], [Command::Configure(c)] if c.window == WINDOWS[2].0));
        let _ = app.update(Message::Avg(AVERAGING[1]));
        assert!(
            matches!(&sent(&mut rx)[..], [Command::Configure(c)] if c.averaging == AVERAGING[1].0)
        );
        assert_eq!(app.cfg.fft_size, 1024);
    }

    // cap:views
    #[test]
    fn x01_add_and_remove_views() {
        let (mut app, _rx) = app();
        let before = kinds(&app);
        assert_eq!(before.len(), 5);
        for k in ViewKind::ALL {
            let n = app.panes.len();
            let _ = app.update(Message::Act(Action::AddView(k)));
            assert_eq!(app.panes.len(), n + 1);
            assert!(kinds(&app).contains(&k));
        }
        let _ = app.update(Message::Act(Action::AddView(ViewKind::Tunnel)));
        let n = app.panes.len();
        let _ = app.update(Message::Act(Action::RemoveView));
        assert_eq!(app.panes.len(), n - 1);
        let p = app.panes.iter().next().map(|(p, _)| *p).unwrap();
        let _ = app.update(Message::ClosePane(p));
        assert_eq!(app.panes.len(), n - 2);
    }

    // cap:multi-mesh
    #[test]
    fn x01_multiple_meshes_each_get_their_own_feed() {
        let (mut app, _rx) = app();
        let _ = app.update(Message::Act(Action::AddView(ViewKind::Mesh3d)));
        let _ = app.update(Message::Act(Action::AddView(ViewKind::Mesh3d)));
        let meshes: Vec<u64> = app
            .panes
            .iter()
            .filter(|(_, p)| p.kind == ViewKind::Mesh3d)
            .map(|(_, p)| p.id)
            .collect();
        assert_eq!(meshes.len(), 3, "default mesh + 2 added");
        let f = sa_core::SpectrumFrame::new(sa_core::FrameKind::PowerDb, vec![-10.0; 8]);
        let _ = app.update(Message::Data(DataEvent::Frame(Arc::new(f))));
        let b = sa_core::SpectrumFrame::new(sa_core::FrameKind::BandsDb, vec![-20.0; 4]);
        let _ = app.update(Message::Data(DataEvent::Frame(Arc::new(b))));
        for id in &meshes {
            assert_eq!(app.feeds[id].len(), 2, "mesh {id} gets power + band frames");
        }
        // Closing one mesh drops only its feed.
        let p = app
            .panes
            .iter()
            .find(|(_, p)| p.id == meshes[0])
            .map(|(p, _)| *p)
            .unwrap();
        let _ = app.update(Message::ClosePane(p));
        assert!(!app.feeds.contains_key(&meshes[0]));
        assert!(app.feeds.contains_key(&meshes[1]) && app.feeds.contains_key(&meshes[2]));
    }

    // cap:transport
    #[test]
    fn x01_pause_resume_and_seek() {
        let (mut app, mut rx) = app();
        sent(&mut rx);
        let _ = app.update(Message::Act(Action::TogglePause));
        assert!(matches!(sent(&mut rx)[..], [Command::Pause]));
        let f = sa_core::SpectrumFrame::new(sa_core::FrameKind::PowerDb, vec![-10.0; 8]);
        let _ = app.update(Message::Data(DataEvent::Frame(Arc::new(f))));
        assert!(
            app.model.spectrum.is_none(),
            "paused: frames are not ingested"
        );
        let _ = app.update(Message::Act(Action::TogglePause));
        assert!(matches!(sent(&mut rx)[..], [Command::Resume]));
        // Not seekable: no command, a notice instead.
        let _ = app.update(Message::Act(Action::Seek(5.0)));
        assert!(sent(&mut rx).is_empty());
        assert!(app.notice.is_some());
        let mut info = sa_ingest::list_sources().remove(0);
        info.seekable = true;
        info.complex = false;
        let _ = app.update(Message::Data(DataEvent::Opened(info, vec![0])));
        sent(&mut rx);
        let _ = app.update(Message::Act(Action::Seek(5.0)));
        assert!(matches!(sent(&mut rx)[..], [Command::Seek(t)] if (t - 5.0).abs() < 1e-9));
        let _ = app.update(Message::Act(Action::Seek(-50.0)));
        assert!(matches!(sent(&mut rx)[..], [Command::Seek(t)] if t == 0.0));
    }

    // cap:export
    #[test]
    fn x01_snapshot_png_writer_roundtrip() {
        let dir = std::env::temp_dir().join(format!("hz-client-x01-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shot.png");
        let rgba: Vec<u8> = (0..4 * 3 * 2).map(|i| (i * 10) as u8).collect();
        write_png(&path, 3, 2, &rgba).unwrap();
        let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
        let mut r = dec.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (3, 2));
        assert_eq!(&buf[..3], &rgba[..3]);
        assert!(
            buf[..info.buffer_size()]
                .chunks_exact(4)
                .all(|p| p[3] == 255),
            "opaque"
        );
        assert!(
            write_png(&path, 3, 3, &rgba).is_err(),
            "size mismatch is an error"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    // cap:list-sources
    #[test]
    fn x01_source_picker_lists_and_opens() {
        let (mut app, mut rx) = app();
        assert!(sent(&mut rx).contains(&Command::ListSources));
        let items = sa_ingest::list_sources();
        assert!(!items.is_empty());
        let _ = app.update(Message::Data(DataEvent::Sources(items.clone())));
        assert_eq!(app.sources.len(), items.len());
        assert!(app.sources[0].to_string().starts_with(&items[0].id));
        let _ = app.update(Message::PickSource(app.sources[1].clone()));
        assert_eq!(sent(&mut rx), vec![Command::Open(items[1].id.clone())]);
        assert_eq!(app.source_input, items[1].id);
    }

    // cap:record
    #[test]
    fn x01_record_key_toggles_session_recording() {
        let (mut app, mut rx) = app();
        sent(&mut rx);
        let _ = app.update(Message::Act(Action::ToggleRecord));
        assert!(sent(&mut rx).is_empty(), "no source yet: nothing to record");
        let info = sa_ingest::list_sources().remove(0);
        let _ = app.update(Message::Data(DataEvent::Opened(info, vec![0])));
        sent(&mut rx);
        let _ = app.update(Message::Act(Action::ToggleRecord));
        assert_eq!(sent(&mut rx), vec![Command::Record(true)]);
        let _ = app.update(Message::Data(DataEvent::Recording {
            active: true,
            detail: "x.wav".into(),
        }));
        let _ = app.update(Message::Act(Action::ToggleRecord));
        assert_eq!(sent(&mut rx), vec![Command::Record(false)]);
        let _ = app.update(Message::Data(DataEvent::Recording {
            active: false,
            detail: "x.wav".into(),
        }));
        assert!(!app.recording);
    }
}
