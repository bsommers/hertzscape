//! Frequency axis for the spectrum and waterfall views: logarithmic for real (audio-style)
//! spectra that start at DC, linear otherwise (IQ / RF, or narrow spans).

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FreqAxis {
    pub log: bool,
    pub lo: f64,
    pub hi: f64,
}

impl Default for FreqAxis {
    fn default() -> Self {
        Self::linear(0.0, 1.0)
    }
}

/// Lowest frequency shown on a log axis.
pub const LOG_FLOOR_HZ: f64 = 20.0;

impl FreqAxis {
    pub fn linear(lo: f64, hi: f64) -> Self {
        Self { log: false, lo, hi }
    }

    /// Axis for a spectrum of `bins` values starting at `f_start` with spacing `f_step`.
    pub fn for_spectrum(f_start: f64, f_step: f64, bins: usize, complex: bool) -> Self {
        let hi = f_start + f_step * bins.saturating_sub(1) as f64;
        let lo_log = LOG_FLOOR_HZ.max(f_step);
        if !complex && f_start <= 0.0 && f_step > 0.0 && hi > lo_log * 10.0 {
            Self {
                log: true,
                lo: lo_log,
                hi,
            }
        } else {
            Self::linear(f_start, hi.max(f_start + f_step.abs().max(1e-9)))
        }
    }

    /// Position of `f` on the axis, 0..=1.
    pub fn frac(&self, f: f64) -> f32 {
        let t = if self.log {
            if f <= self.lo {
                0.0
            } else {
                (f / self.lo).ln() / (self.hi / self.lo).ln()
            }
        } else {
            (f - self.lo) / (self.hi - self.lo)
        };
        if t.is_finite() {
            t.clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    /// Frequency at axis position `t` (0..=1).
    pub fn freq(&self, t: f64) -> f64 {
        if self.log {
            self.lo * (self.hi / self.lo).powf(t)
        } else {
            self.lo + (self.hi - self.lo) * t
        }
    }

    /// Resample a spectrum to `cols` screen columns with max-hold over the bins each column
    /// covers (nearest bin when a column is narrower than one bin).
    pub fn columns(&self, db: &[f32], f_start: f64, f_step: f64, cols: usize) -> Vec<f32> {
        if db.is_empty() || cols == 0 || f_step <= 0.0 {
            return vec![f32::NAN; cols];
        }
        let last = db.len() - 1;
        let bin = |f: f64| (f - f_start) / f_step;
        (0..cols)
            .map(|c| {
                let a = bin(self.freq(c as f64 / cols as f64));
                let b = bin(self.freq((c + 1) as f64 / cols as f64));
                let ia = a.ceil().max(0.0) as usize;
                let ib = (b.floor().max(0.0) as usize).min(last);
                if ia <= ib && ia <= last {
                    db[ia..=ib]
                        .iter()
                        .copied()
                        .fold(f32::NEG_INFINITY, f32::max)
                } else {
                    db[(((a + b) * 0.5).round().max(0.0) as usize).min(last)]
                }
            })
            .collect()
    }

    /// Grid ticks: 1-2-5 per decade on a log axis, 10 divisions on a linear one.
    pub fn ticks(&self) -> Vec<f64> {
        if self.log {
            let mut v = Vec::new();
            let mut dec = 10f64.powf(self.lo.log10().floor());
            while dec <= self.hi {
                for m in [1.0, 2.0, 5.0] {
                    let f = dec * m;
                    if f >= self.lo * 0.999 && f <= self.hi * 1.001 {
                        v.push(f);
                    }
                }
                dec *= 10.0;
            }
            v
        } else {
            (0..=10).map(|i| self.freq(i as f64 / 10.0)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g01_axis_choice() {
        assert!(FreqAxis::for_spectrum(0.0, 11.7, 2049, false).log);
        assert!(
            !FreqAxis::for_spectrum(0.0, 11.7, 2049, true).log,
            "IQ is linear"
        );
        assert!(!FreqAxis::for_spectrum(-1e6, 500.0, 4096, true).log);
        assert!(
            !FreqAxis::for_spectrum(0.0, 1.0, 50, false).log,
            "too narrow for log"
        );
    }

    #[test]
    fn g01_axis_frac_freq_roundtrip() {
        let a = FreqAxis::for_spectrum(0.0, 10.0, 2001, false);
        assert_eq!((a.lo, a.hi), (20.0, 20_000.0));
        assert_eq!(a.frac(20.0), 0.0);
        assert_eq!(a.frac(20_000.0), 1.0);
        assert!((a.frac(632.455) - 0.5).abs() < 1e-3);
        assert!((a.freq(0.5) - 632.455).abs() < 0.01);
        assert_eq!(a.frac(5.0), 0.0);
        let l = FreqAxis::linear(-100.0, 100.0);
        assert_eq!(l.frac(0.0), 0.5);
        assert_eq!(l.freq(1.0), 100.0);
    }

    #[test]
    fn g01_axis_columns_max_hold() {
        let l = FreqAxis::linear(0.0, 70.0);
        let db = [1.0, 5.0, 2.0, 3.0, 0.0, 9.0, 4.0, 4.0];
        let c = l.columns(&db, 0.0, 10.0, 2);
        assert_eq!(c, vec![5.0, 9.0]);
        // Log axis: every column defined, the peak survives, low columns repeat bins.
        let lg = FreqAxis::for_spectrum(0.0, 10.0, 2001, false);
        let mut d = vec![-100.0; 2001];
        d[100] = -3.0; // 1 kHz
        let c = lg.columns(&d, 0.0, 10.0, 300);
        assert_eq!(c.len(), 300);
        assert!(c.iter().all(|v| v.is_finite()));
        let at = (lg.frac(1000.0) * 300.0) as usize;
        assert!(c[at.saturating_sub(1)..=at + 1].contains(&-3.0));
        assert!(lg.columns(&[], 0.0, 1.0, 3).iter().all(|v| v.is_nan()));
    }

    #[test]
    fn g01_axis_ticks() {
        let lg = FreqAxis::for_spectrum(0.0, 10.0, 2001, false);
        let t = lg.ticks();
        assert_eq!(t.first(), Some(&20.0));
        assert!(t.contains(&1000.0) && t.contains(&20_000.0));
        assert_eq!(FreqAxis::linear(0.0, 10.0).ticks().len(), 11);
    }
}
