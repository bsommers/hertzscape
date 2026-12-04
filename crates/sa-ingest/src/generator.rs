//! Deterministic signal generator: `gen:<kind>?f=&fs=&amp=&seed=&iq=0|1&fc=&dur=`.
//!
//! Extra per-kind parameters: `f1=` (chirp end, default 20 kHz), `m=` (AM/FM modulation
//! frequency, default f/10), `depth=` (AM, default 0.5), `dev=` (FM/FSK deviation, default
//! f/4), `baud=` (FSK/QPSK symbol rate, default 100), `n=` (multitone count, default 4).
//! With `iq=1` the output is complex baseband (tones at `f` offset from `fc`); otherwise
//! real. All randomness comes from a ChaCha8 stream seeded by `seed=`, so output is
//! bit-identical across runs.

use std::f64::consts::{PI, TAU};

use rand_chacha::ChaCha8Rng;
use rand_core::{RngCore, SeedableRng};
use sa_core::{Block, Complex32, Samples, Source, SourceError, SourceInfo, SourceKind};

use crate::{MAX_BLOCK_SAMPLES, t0_ns, uri::Uri};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Sine,
    Chirp,
    Noise,
    Multitone,
    Am,
    Fm,
    Fsk,
    Qpsk,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Sine,
        Kind::Chirp,
        Kind::Noise,
        Kind::Multitone,
        Kind::Am,
        Kind::Fm,
        Kind::Fsk,
        Kind::Qpsk,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Sine => "sine",
            Kind::Chirp => "chirp",
            Kind::Noise => "noise",
            Kind::Multitone => "multitone",
            Kind::Am => "am",
            Kind::Fm => "fm",
            Kind::Fsk => "fsk",
            Kind::Qpsk => "qpsk",
        }
    }

    fn parse(s: &str) -> Result<Self, SourceError> {
        Self::ALL
            .into_iter()
            .find(|k| k.name() == s)
            .ok_or_else(|| SourceError::Unsupported(format!("generator kind {s:?}")))
    }
}

#[derive(Clone, Debug)]
pub struct GenParams {
    pub kind: Kind,
    pub f: f64,
    pub fs: f64,
    pub amp: f64,
    pub seed: u64,
    pub iq: bool,
    pub fc: f64,
    pub dur: Option<f64>,
    pub f1: f64,
    pub m: f64,
    pub depth: f64,
    pub dev: f64,
    pub baud: f64,
    pub n: u32,
}

impl GenParams {
    pub fn new(kind: Kind) -> Self {
        let f = if kind == Kind::Chirp { 20.0 } else { 1000.0 };
        Self {
            kind,
            f,
            fs: 48_000.0,
            amp: 0.5,
            seed: 0,
            iq: false,
            fc: 0.0,
            dur: None,
            f1: 20_000.0,
            m: f / 10.0,
            depth: 0.5,
            dev: f / 4.0,
            baud: 100.0,
            n: 4,
        }
    }
}

pub struct Generator {
    p: GenParams,
    info: SourceInfo,
    rng: ChaCha8Rng,
    seq: u64,
    pos: u64,
    total: Option<u64>,
    /// Carrier / instantaneous phase accumulator (radians, wrapped).
    phase: f64,
    /// Modulation phase accumulator.
    mphase: f64,
    /// Current symbol and samples left in it (FSK/QPSK).
    symbol: u32,
    sym_left: f64,
    /// Spare Gaussian from Box-Muller.
    spare: Option<f64>,
}

impl Generator {
    pub fn from_uri(u: &mut Uri) -> Result<Self, SourceError> {
        let kind = Kind::parse(&u.target)?;
        let mut p = GenParams::new(kind);
        if let Some(f) = u.f64("f")? {
            p.f = f;
            p.m = f / 10.0;
            p.dev = f / 4.0;
        }
        p.fs = u.sample_rate("fs", Some(p.fs))?;
        p.amp = u.f64("amp")?.unwrap_or(p.amp);
        p.seed = u.u64("seed")?.unwrap_or(0);
        p.iq = match u.str("iq").as_deref() {
            None | Some("0") | Some("false") => false,
            Some("1") | Some("true") => true,
            Some(v) => return Err(SourceError::Malformed(format!("iq={v:?} must be 0 or 1"))),
        };
        p.fc = u.f64("fc")?.unwrap_or(0.0);
        p.dur = u.f64("dur")?;
        p.f1 = u.f64("f1")?.unwrap_or(p.f1);
        p.m = u.f64("m")?.unwrap_or(p.m);
        p.depth = u.f64("depth")?.unwrap_or(p.depth);
        p.dev = u.f64("dev")?.unwrap_or(p.dev);
        p.baud = u.f64("baud")?.unwrap_or(p.baud);
        if let Some(n) = u.u64("n")? {
            p.n = n.clamp(1, 64) as u32;
        }
        u.finish()?;
        Self::new(p)
    }

    pub fn new(p: GenParams) -> Result<Self, SourceError> {
        crate::uri::check_rate(p.fs)?;
        for (name, v) in [
            ("f", p.f),
            ("amp", p.amp),
            ("fc", p.fc),
            ("f1", p.f1),
            ("m", p.m),
            ("depth", p.depth),
            ("dev", p.dev),
        ] {
            if !v.is_finite() {
                return Err(SourceError::Malformed(format!(
                    "gen: {name}={v} not finite"
                )));
            }
        }
        if !(p.baud.is_finite() && p.baud > 0.0) {
            return Err(SourceError::Malformed(format!(
                "gen: baud={} must be > 0",
                p.baud
            )));
        }
        let total = match p.dur {
            None => None,
            Some(d) if d.is_finite() && d > 0.0 => Some((d * p.fs).round() as u64),
            Some(d) => return Err(SourceError::Malformed(format!("gen: dur={d} must be > 0"))),
        };
        let info = SourceInfo {
            id: preset_id(&p),
            kind: SourceKind::Generator,
            sample_rate: p.fs,
            center_hz: if p.iq { p.fc } else { 0.0 },
            channels: 1,
            complex: p.iq,
            seekable: false,
            duration_s: p.dur,
        };
        Ok(Self {
            rng: ChaCha8Rng::seed_from_u64(p.seed),
            p,
            info,
            seq: 0,
            pos: 0,
            total,
            phase: 0.0,
            mphase: 0.0,
            symbol: 0,
            sym_left: 0.0,
            spare: None,
        })
    }

    fn uniform(&mut self) -> f64 {
        // 53 random bits -> [0, 1).
        (self.rng.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    fn gauss(&mut self) -> f64 {
        if let Some(s) = self.spare.take() {
            return s;
        }
        let u1 = self.uniform().max(f64::MIN_POSITIVE);
        let u2 = self.uniform();
        let r = (-2.0 * u1.ln()).sqrt();
        self.spare = Some(r * (TAU * u2).sin());
        r * (TAU * u2).cos()
    }

    fn next_symbol(&mut self, alphabet: u32) {
        if self.sym_left <= 0.0 {
            self.symbol = (self.rng.next_u32()) % alphabet;
            self.sym_left += self.p.fs / self.p.baud;
        }
        self.sym_left -= 1.0;
    }

    /// Next sample as (re, im). Real output uses only `re`.
    fn sample(&mut self) -> (f64, f64) {
        let p = &self.p;
        let fs = p.fs;
        let t = self.pos as f64 / fs;
        let a = p.amp;
        let wrap = |x: f64| x.rem_euclid(TAU);
        match p.kind {
            Kind::Sine => {
                let ph = self.phase;
                self.phase = wrap(ph + TAU * p.f / fs);
                (a * ph.cos(), a * ph.sin())
            }
            Kind::Chirp => {
                // Linear sweep f -> f1 over `dur` (or 1 s, repeating).
                let period = p.dur.unwrap_or(1.0);
                let tt = t % period;
                let ph = TAU * (p.f * tt + (p.f1 - p.f) / (2.0 * period) * tt * tt);
                (a * ph.cos(), a * ph.sin())
            }
            Kind::Noise => {
                let (iq, amp) = (p.iq, a);
                let re = self.gauss();
                let im = if iq { self.gauss() } else { 0.0 };
                // Complex noise splits the power evenly between I and Q.
                let s = if iq { amp / 2f64.sqrt() } else { amp };
                (s * re, s * im)
            }
            Kind::Multitone => {
                let n = p.n.max(1);
                let (mut re, mut im) = (0.0, 0.0);
                for k in 1..=n {
                    let ph = TAU * p.f * k as f64 * t;
                    re += ph.cos();
                    im += ph.sin();
                }
                (a * re / n as f64, a * im / n as f64)
            }
            Kind::Am => {
                let env = (1.0 + p.depth * (TAU * p.m * t).cos()) / (1.0 + p.depth.abs());
                let ph = TAU * p.f * t;
                (a * env * ph.cos(), a * env * ph.sin())
            }
            Kind::Fm => {
                let ph = self.phase;
                let inst = p.f + p.dev * self.mphase.cos();
                self.mphase = wrap(self.mphase + TAU * p.m / fs);
                self.phase = wrap(ph + TAU * inst / fs);
                (a * ph.cos(), a * ph.sin())
            }
            Kind::Fsk => {
                self.next_symbol(2);
                let p = &self.p;
                let inst = if self.symbol == 0 {
                    p.f - p.dev
                } else {
                    p.f + p.dev
                };
                let ph = self.phase;
                self.phase = wrap(ph + TAU * inst / p.fs);
                (a * ph.cos(), a * ph.sin())
            }
            Kind::Qpsk => {
                self.next_symbol(4);
                let p = &self.p;
                let ph = self.phase + PI / 4.0 + self.symbol as f64 * PI / 2.0;
                self.phase = wrap(self.phase + TAU * p.f / p.fs);
                (a * ph.cos(), a * ph.sin())
            }
        }
    }
}

impl Source for Generator {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    fn read(&mut self, max_samples: usize) -> Result<Option<Block>, SourceError> {
        let mut n = max_samples.clamp(1, MAX_BLOCK_SAMPLES) as u64;
        if let Some(total) = self.total {
            n = n.min(total.saturating_sub(self.pos));
            if n == 0 {
                return Ok(None);
            }
        }
        let start = self.pos;
        let samples = if self.p.iq {
            let mut v = Vec::with_capacity(n as usize);
            for _ in 0..n {
                let (re, im) = self.sample();
                v.push(Complex32::new(re as f32, im as f32));
                self.pos += 1;
            }
            Samples::Complex(v)
        } else {
            let mut v = Vec::with_capacity(n as usize);
            for _ in 0..n {
                v.push(self.sample().0 as f32);
                self.pos += 1;
            }
            Samples::Real {
                channels: 1,
                data: v,
            }
        };
        let block = Block {
            seq: self.seq,
            t0_ns: t0_ns(start, self.p.fs),
            sample_rate: self.p.fs,
            center_hz: self.info.center_hz,
            samples,
        };
        self.seq += 1;
        Ok(Some(block))
    }
}

fn preset_id(p: &GenParams) -> String {
    let mut s = format!("gen:{}?f={}&fs={}", p.kind.name(), p.f, p.fs);
    if p.iq {
        s.push_str(&format!("&iq=1&fc={}", p.fc));
    }
    s
}

/// One preset per generator kind (real at 48 kHz; QPSK as complex IQ).
pub fn presets() -> Vec<SourceInfo> {
    Kind::ALL
        .into_iter()
        .map(|k| {
            let mut p = GenParams::new(k);
            if k == Kind::Qpsk {
                p.iq = true;
                p.fs = 2.4e6;
                p.f = 100e3;
                p.fc = 100e6;
                p.baud = 50e3;
            }
            Generator::new(p)
                .expect("preset params are valid")
                .info
                .clone()
        })
        .collect()
}
