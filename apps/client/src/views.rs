//! 2D views: canvas programs (spectrum, scope, grids) and image-backed views (waterfall,
//! band strip, constellation). Static grids are cached per size; traces are decimated to the
//! pixel width with `sa_dsp::decimate_max` before tessellation.

use crate::model::{Model, Trace};
use crate::style::{alpha, colors};
use iced::alignment::Vertical;
use iced::mouse;
use iced::widget::canvas::{self, Cache, Frame, Geometry, Path, Stroke, Text};
use iced::{Color, Font, Pixels, Point, Rectangle, Renderer, Size, Theme, alignment};
use std::cell::Cell;

/// Plot insets (px): room for dB labels on the left and Hz labels at the bottom.
const LEFT: f32 = 46.0;
const BOTTOM: f32 = 18.0;
const TOP: f32 = 8.0;
const RIGHT: f32 = 10.0;

pub fn fmt_hz(f: f64) -> String {
    let a = f.abs();
    if a >= 1e9 {
        format!("{:.3} GHz", f / 1e9)
    } else if a >= 1e6 {
        format!("{:.3} MHz", f / 1e6)
    } else if a >= 1e3 {
        format!("{:.2} kHz", f / 1e3)
    } else if a > 0.0 && a < 1.0 {
        format!("{f:.3} Hz")
    } else {
        format!("{f:.0} Hz")
    }
}

/// Like [`fmt_hz`], but with enough decimals to resolve `res` Hz (e.g. the frame's bin step or
/// the axis tick spacing), so zoomed sub-Hz bins and 100 MHz ± 1 kHz ticks stay distinct.
pub fn fmt_hz_step(f: f64, res: f64) -> String {
    let a = f.abs();
    let (div, unit, default_dp) = if a >= 1e9 {
        (1e9, "GHz", 3)
    } else if a >= 1e6 {
        (1e6, "MHz", 3)
    } else if a >= 1e3 {
        (1e3, "kHz", 2)
    } else {
        (1.0, "Hz", 0)
    };
    if !(res.is_finite() && res > 0.0) {
        return fmt_hz(f);
    }
    let need = (-(res / div).log10()).ceil().clamp(0.0, 12.0) as usize;
    if need <= default_dp {
        fmt_hz(f)
    } else {
        format!("{:.*} {unit}", need, f / div)
    }
}

fn plot_rect(size: Size) -> Rectangle {
    Rectangle {
        x: LEFT,
        y: TOP,
        width: (size.width - LEFT - RIGHT).max(1.0),
        height: (size.height - TOP - BOTTOM).max(1.0),
    }
}

fn label(frame: &mut Frame, s: String, at: Point, color: Color, ax: alignment::Horizontal) {
    frame.fill_text(Text {
        content: s,
        position: at,
        color,
        size: Pixels(10.0),
        font: Font::MONOSPACE,
        align_x: ax.into(),
        align_y: Vertical::Center,
        ..Text::default()
    });
}

/// Draw a glowing polyline: a wide faint stroke under a thin bright one.
fn glow_line(frame: &mut Frame, path: &Path, color: Color, width: f32) {
    frame.stroke(
        path,
        Stroke::default()
            .with_color(alpha(color, 0.18))
            .with_width(width * 4.0),
    );
    frame.stroke(
        path,
        Stroke::default()
            .with_color(alpha(color, 0.35))
            .with_width(width * 2.0),
    );
    frame.stroke(path, Stroke::default().with_color(color).with_width(width));
}

/// dB / frequency grid shared by spectrum and waterfall overlays.
fn draw_grid(frame: &mut Frame, size: Size, f_range: Option<(f64, f64)>, db: Option<(f32, f32)>) {
    let c = colors();
    let r = plot_rect(size);
    let minor = Stroke::default()
        .with_color(alpha(c.grid_minor, 0.55))
        .with_width(1.0);
    frame.stroke_rectangle(
        r.position(),
        r.size(),
        Stroke::default()
            .with_color(alpha(c.grid_major, 0.5))
            .with_width(1.0),
    );
    if let Some((lo, hi)) = db {
        let step = 20.0;
        let mut v = (lo / step).ceil() * step;
        while v <= hi {
            let y = r.y + r.height * (1.0 - (v - lo) / (hi - lo));
            frame.stroke(
                &Path::line(Point::new(r.x, y), Point::new(r.x + r.width, y)),
                minor,
            );
            label(
                frame,
                format!("{v:.0}"),
                Point::new(r.x - 6.0, y),
                c.muted,
                alignment::Horizontal::Right,
            );
            v += step;
        }
    }
    if let Some((f0, f1)) = f_range {
        let n = ((r.width / 110.0).floor() as usize).clamp(2, 10);
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let x = r.x + r.width * t;
            frame.stroke(
                &Path::line(Point::new(x, r.y), Point::new(x, r.y + r.height)),
                minor,
            );
            let ax = match i {
                0 => alignment::Horizontal::Left,
                _ if i == n => alignment::Horizontal::Right,
                _ => alignment::Horizontal::Center,
            };
            label(
                frame,
                fmt_hz_step(f0 + (f1 - f0) * t as f64, (f1 - f0) / n as f64),
                Point::new(x, r.y + r.height + BOTTOM / 2.0 + 1.0),
                c.muted,
                ax,
            );
        }
    }
}

/// Grid key: invalidate the cached grid when the axes change.
type GridKey = (u64, u64, i32, i32);

fn grid_key(f: Option<(f64, f64)>, db: (f32, f32)) -> GridKey {
    let (a, b) = f.unwrap_or((0.0, 0.0));
    (a.to_bits(), b.to_bits(), db.0 as i32, db.1 as i32)
}

#[derive(Default)]
pub struct GridState {
    cache: Cache,
    key: Cell<Option<GridKey>>,
}

impl GridState {
    fn draw(
        &self,
        renderer: &Renderer,
        size: Size,
        f: Option<(f64, f64)>,
        db: Option<(f32, f32)>,
    ) -> Geometry {
        let key = grid_key(f, db.unwrap_or((0.0, 0.0)));
        if self.key.get() != Some(key) {
            self.cache.clear();
            self.key.set(Some(key));
        }
        self.cache
            .draw(renderer, size, |frame| draw_grid(frame, size, f, db))
    }
}

fn f_range(t: &Trace) -> (f64, f64) {
    (t.f_start, t.f_end())
}

/// Spectrum trace with peak hold, fill, and peak labels.
pub struct SpectrumView<'a> {
    pub model: &'a Model,
}

impl<Message> canvas::Program<Message> for SpectrumView<'_> {
    type State = GridState;

    fn draw(
        &self,
        state: &GridState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let c = colors();
        let m = self.model;
        let size = bounds.size();
        let db = m.db_range;
        let fr = m.spectrum.as_ref().map(f_range);
        let grid = state.draw(renderer, size, fr, Some(db));
        let mut frame = Frame::new(renderer, size);
        let r = plot_rect(size);
        let Some(trace) = &m.spectrum else {
            label(
                &mut frame,
                "waiting for frames…".into(),
                Point::new(r.center_x(), r.center_y()),
                c.muted,
                alignment::Horizontal::Center,
            );
            return vec![grid, frame.into_geometry()];
        };
        let w = r.width.max(1.0) as usize;
        let y_of = |v: f32| {
            let t = ((v - db.0) / (db.1 - db.0)).clamp(0.0, 1.0);
            r.y + r.height * (1.0 - t)
        };
        let poly = |vals: &[f32]| {
            let n = vals.len().max(2) - 1;
            Path::new(|b| {
                for (i, v) in vals.iter().enumerate() {
                    let p = Point::new(r.x + r.width * i as f32 / n as f32, y_of(*v));
                    if i == 0 { b.move_to(p) } else { b.line_to(p) }
                }
            })
        };
        let vals = m.spectrum_trace(w);
        if vals.len() >= 2 {
            let n = vals.len() - 1;
            let fill = Path::new(|b| {
                b.move_to(Point::new(r.x, r.y + r.height));
                for (i, v) in vals.iter().enumerate() {
                    b.line_to(Point::new(r.x + r.width * i as f32 / n as f32, y_of(*v)));
                }
                b.line_to(Point::new(r.x + r.width, r.y + r.height));
                b.close();
            });
            frame.fill(&fill, alpha(c.cyan, 0.07));
            let hold = m.peak_hold_trace(w);
            if hold.len() == vals.len() {
                frame.stroke(
                    &poly(&hold),
                    Stroke::default()
                        .with_color(alpha(c.magenta, 0.75))
                        .with_width(1.0),
                );
            }
            glow_line(&mut frame, &poly(&vals), c.cyan, 1.4);
        }
        // Peak labels: only peaks visibly above the floor, laid out left to right in up to
        // four rows so neighbouring labels never overlap.
        let (f0, f1) = f_range(trace);
        if f1 > f0 {
            let mut pts: Vec<(Point, String)> = m
                .peaks
                .iter()
                .filter(|(_, lvl)| *lvl > db.0 + 12.0)
                .filter_map(|(hz, lvl)| {
                    let t = ((hz - f0) / (f1 - f0)) as f32;
                    (0.0..=1.0).contains(&t).then(|| {
                        (
                            Point::new(r.x + r.width * t, y_of(*lvl)),
                            format!(
                                "{} {:.1}",
                                fmt_hz_step(*hz, trace.f_step)
                                    .replace(" Hz", "")
                                    .replace(" k", "k")
                                    .replace(" M", "M")
                                    .replace(" G", "G"),
                                lvl
                            ),
                        )
                    })
                })
                .collect();
            pts.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
            // Merge split maxima of one tone (closer than 4 px): keep the higher.
            pts.dedup_by(|b, a| {
                let near = (b.0.x - a.0.x).abs() < 4.0;
                if near && b.0.y < a.0.y {
                    std::mem::swap(a, b);
                }
                near
            });
            let mut row_end = [f32::MIN; 4];
            for (p, s) in pts {
                frame.fill(&Path::circle(p, 3.0), c.amber);
                frame.stroke(
                    &Path::circle(p, 6.0),
                    Stroke::default()
                        .with_color(alpha(c.amber, 0.4))
                        .with_width(1.0),
                );
                let w = s.chars().count() as f32 * 6.1;
                let x = (p.x - w / 2.0).clamp(r.x + 2.0, r.x + r.width - w - 2.0);
                let Some(row) = row_end.iter().position(|end| x > *end + 6.0) else {
                    continue;
                };
                row_end[row] = x + w;
                // Labels sit in a header band at the top of the plot, tied to the marker by a
                // leader line.
                let y = r.y + 8.0 + row as f32 * 12.0;
                if p.y - 7.0 > y + 6.0 {
                    frame.stroke(
                        &Path::line(Point::new(p.x, p.y - 7.0), Point::new(p.x, y + 5.0)),
                        Stroke::default()
                            .with_color(alpha(c.amber, 0.35))
                            .with_width(1.0),
                    );
                }
                label(
                    &mut frame,
                    s,
                    Point::new(x, y),
                    c.amber,
                    alignment::Horizontal::Left,
                );
            }
        }
        if m.stats.overload {
            label(
                &mut frame,
                "OVERLOAD".into(),
                Point::new(r.x + r.width - 4.0, r.y + 10.0),
                c.magenta,
                alignment::Horizontal::Right,
            );
        }
        vec![grid, frame.into_geometry()]
    }
}

/// Frequency grid overlay for the waterfall (no dB axis).
pub struct FreqOverlay<'a> {
    pub model: &'a Model,
}

impl<Message> canvas::Program<Message> for FreqOverlay<'_> {
    type State = GridState;

    fn draw(
        &self,
        state: &GridState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let fr = self.model.spectrum.as_ref().map(f_range);
        vec![state.draw(renderer, bounds.size(), fr, None)]
    }
}

/// Insets for image views so their pixels line up with the canvas plot rectangle.
pub fn image_padding() -> iced::Padding {
    iced::Padding {
        top: TOP + 1.0,
        right: RIGHT + 1.0,
        bottom: BOTTOM + 1.0,
        left: LEFT + 1.0,
    }
}

/// Oscilloscope trace (min/max per column).
pub struct ScopeView<'a> {
    pub model: &'a Model,
}

impl<Message> canvas::Program<Message> for ScopeView<'_> {
    type State = GridState;

    fn draw(
        &self,
        state: &GridState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let c = colors();
        let size = bounds.size();
        let m = self.model;
        let grid = state.draw(renderer, size, None, None);
        let mut frame = Frame::new(renderer, size);
        let r = plot_rect(size);
        let mid = r.y + r.height / 2.0;
        frame.stroke(
            &Path::line(Point::new(r.x, mid), Point::new(r.x + r.width, mid)),
            Stroke::default()
                .with_color(alpha(c.grid_major, 0.45))
                .with_width(1.0),
        );
        let vals = m.scope_trace(r.width as usize);
        let dur = if m.scope_rate > 0.0 {
            vals.len() as f64 / m.scope_rate
        } else {
            0.0
        };
        if vals.len() >= 2 {
            let peak = vals.iter().fold(0.0f32, |a, v| a.max(v.abs()));
            let gain = if peak > 1e-6 { 0.9 / peak } else { 1.0 };
            let n = vals.len() - 1;
            let path = Path::new(|b| {
                for (i, v) in vals.iter().enumerate() {
                    let p = Point::new(
                        r.x + r.width * i as f32 / n as f32,
                        mid - (v * gain).clamp(-1.0, 1.0) * r.height / 2.0,
                    );
                    if i == 0 { b.move_to(p) } else { b.line_to(p) }
                }
            });
            glow_line(&mut frame, &path, c.lime, 1.2);
            label(
                &mut frame,
                format!("{:.1} ms  ×{gain:.1}", dur * 1e3),
                Point::new(r.x + r.width - 4.0, r.y + r.height + BOTTOM / 2.0 + 1.0),
                c.muted,
                alignment::Horizontal::Right,
            );
        } else {
            label(
                &mut frame,
                "no time samples".into(),
                Point::new(r.center_x(), r.center_y()),
                c.muted,
                alignment::Horizontal::Center,
            );
        }
        vec![grid, frame.into_geometry()]
    }
}

/// Polar grid for the constellation (unit circle = 80% of the half-size, like the image).
pub struct PolarGrid {
    pub has_iq: bool,
}

impl<Message> canvas::Program<Message> for PolarGrid {
    type State = Cache;

    fn draw(
        &self,
        cache: &Cache,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let c = colors();
        let size = bounds.size();
        let g = cache.draw(renderer, size, |frame| {
            let side = size.width.min(size.height);
            let center = Point::new(size.width / 2.0, size.height / 2.0);
            let unit = 0.4 * side;
            let s = Stroke::default()
                .with_color(alpha(c.grid_minor, 0.8))
                .with_width(1.0);
            for k in [0.5, 1.0] {
                frame.stroke(&Path::circle(center, unit * k), s);
            }
            frame.stroke(
                &Path::line(
                    Point::new(center.x - side / 2.0, center.y),
                    Point::new(center.x + side / 2.0, center.y),
                ),
                s,
            );
            frame.stroke(
                &Path::line(
                    Point::new(center.x, center.y - side / 2.0),
                    Point::new(center.x, center.y + side / 2.0),
                ),
                s,
            );
        });
        let mut out = vec![g];
        if !self.has_iq {
            let mut frame = Frame::new(renderer, size);
            label(
                &mut frame,
                "needs a complex (IQ) source".into(),
                Point::new(size.width / 2.0, size.height - 14.0),
                c.muted,
                alignment::Horizontal::Center,
            );
            out.push(frame.into_geometry());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c01_fmt_hz_units() {
        assert_eq!(fmt_hz(440.0), "440 Hz");
        assert_eq!(fmt_hz(12_500.0), "12.50 kHz");
        assert_eq!(fmt_hz(-2.5e6), "-2.500 MHz");
        assert_eq!(fmt_hz(1.09e9), "1.090 GHz");
        assert_eq!(fmt_hz(0.244), "0.244 Hz");
    }

    // cap:zoom (T14): zoomed readouts show sub-Hz digits when the bin step is < 1 Hz.
    #[test]
    fn c01_fmt_hz_step_sub_hz() {
        assert_eq!(fmt_hz_step(10_005.5, 0.24), "10.0055 kHz");
        assert_eq!(fmt_hz_step(100_012_345.25, 2.44), "100.012345 MHz");
        assert_eq!(fmt_hz_step(0.244, 0.00244), "0.244 Hz");
        assert_eq!(fmt_hz_step(440.5, 0.5), "440.5 Hz");
        assert_eq!(
            fmt_hz_step(12_500.0, 47.0),
            "12.50 kHz",
            "coarse step: unchanged"
        );
        assert_eq!(fmt_hz_step(100.1e6, 1000.0), "100.100 MHz");
        assert_eq!(fmt_hz_step(100.1e6, 0.0), "100.100 MHz");
    }
}
