//! Z-01..Z-04 (T14): zoom FFT = NCO mix → FIR decimation → FFT.
mod common;
use common::*;
use sa_core::*;
use sa_dsp::Analyzer;
use sa_dsp::zoom::{Mixer, Nco};
use std::f64::consts::TAU;

fn zoomed(n: u32, window: Window, center_hz: f64, span_hz: f64) -> AnalyzerConfig {
    AnalyzerConfig {
        zoom: Some(Zoom { center_hz, span_hz }),
        ..plain(n, window)
    }
}

fn last_power(frames: &[SpectrumFrame]) -> &SpectrumFrame {
    of_kind(frames, FrameKind::PowerDb)
        .into_iter()
        .last()
        .expect("a PowerDb frame")
}

/// Complex tone at `off_hz` (relative to the source centre), amplitude `amp`.
fn ctone(off_hz: f64, fs: f64, amp: f64, len: usize) -> Vec<Complex32> {
    (0..len)
        .map(|i| {
            let ph = TAU * off_hz * i as f64 / fs;
            Complex32::new((amp * ph.cos()) as f32, (amp * ph.sin()) as f32)
        })
        .collect()
}

fn complex_block(fs: f64, center: f64, x: Vec<Complex32>) -> Block {
    Block {
        seq: 0,
        t0_ns: 0,
        sample_rate: fs,
        center_hz: center,
        samples: Samples::Complex(x),
    }
}

#[test]
fn z01_two_tones_5hz_apart_resolved_at_span_1khz() {
    const FS: f64 = 48_000.0;
    let len = 120_000;
    let a = sine(10_000.0, FS, 0.5, len);
    let b = sine(10_005.0, FS, 0.5, len);
    let x: Vec<f32> = a.iter().zip(&b).map(|(p, q)| p + q).collect();

    let mut cfg = zoomed(1024, Window::Hann, 10_000.0, 1_000.0);
    cfg.peaks = 2;
    let mut an = Analyzer::new(cfg, &info_real(FS, 1)).unwrap();
    let plan = an.zoom_plan().unwrap();
    assert_eq!(plan.decimation, 48);
    assert_eq!(plan.fs_out, 1_000.0);
    let out = an.push(&real_block(0, 0, FS, 1, x));
    let p = last_power(&out);
    assert!(
        p.complex_source && p.fftshifted,
        "real input is complex after mixing"
    );
    assert_eq!(p.data.len(), 1024, "texture contract: fft_size bins");
    assert_eq!(p.f_start_hz, 10_000.0 - 500.0);
    assert_eq!(p.f_step_hz, 1_000.0 / 1024.0);

    // both tones found within 0.3 Hz, at about -6 dBFS (amplitude 0.5)
    let pk = of_kind(&out, FrameKind::Peaks).into_iter().last().unwrap();
    let wire = sa_proto::decode(&sa_proto::encode(pk)).unwrap();
    let mut hz: Vec<f64> = (0..wire.peak_count())
        .map(|i| wire.peak_hz(i).unwrap())
        .collect();
    hz.sort_by(f64::total_cmp);
    assert_eq!(hz.len(), 2, "{hz:?}");
    assert!((hz[0] - 10_000.0).abs() < 0.3, "{hz:?}");
    assert!((hz[1] - 10_005.0).abs() < 0.3, "{hz:?}");
    for i in 0..2 {
        let db = wire.data[2 * i + 1];
        assert!((db + 6.02).abs() < 1.5, "peak level {db}");
    }
    // a real dip between them
    let bin = |f: f64| ((f - p.f_start_hz) / p.f_step_hz).round() as usize;
    let dip = p.data[bin(10_000.0) + 1..bin(10_005.0)]
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    let lo = p.data[bin(10_000.0)].min(p.data[bin(10_005.0)]);
    println!(
        "Z-01: peaks {:.3} / {:.3} Hz, dip {:.1} dB below the weaker peak",
        hz[0],
        hz[1],
        lo - dip
    );
    assert!(lo - dip > 20.0, "dip only {} dB", lo - dip);

    // Without zoom the same tones share one 47 Hz bin.
    let mut full = Analyzer::new(plain(1024, Window::Hann), &info_real(FS, 1)).unwrap();
    let a = sine(10_000.0, FS, 0.5, 1024);
    let b = sine(10_005.0, FS, 0.5, 1024);
    let x: Vec<f32> = a.iter().zip(&b).map(|(p, q)| p + q).collect();
    let out = full.push(&real_block(0, 0, FS, 1, x));
    assert!(last_power(&out).f_step_hz > 40.0);
}

#[test]
fn z02_nco_phase_drift_below_1e_6_rad_after_1e9_samples() {
    // f / fs = 12345.6875 / 48000 = 197531 / 768000 exactly (both are exact f64 values).
    let (num, den) = (197_531u128, 768_000u128);
    let exact_rad = |n: u64| (u128::from(n) * num % den) as f64 / den as f64 * TAU;
    let circ = |a: f64, b: f64| {
        let d = (a - b).rem_euclid(TAU);
        d.min(TAU - d)
    };

    let mut nco = Nco::new(12_345.687_5, 48_000.0);
    const N: u64 = 1_000_000_000;
    for _ in 0..N {
        nco.step();
    }
    let drift = circ(nco.phase_rad(), exact_rad(N));
    let mut jump = Nco::new(12_345.687_5, 48_000.0);
    jump.advance(N);
    assert_eq!(jump, nco, "advance(n) == n steps");
    println!("Z-02: NCO phase error after 1e9 samples = {drift:.3e} rad");
    assert!(drift < 1e-6, "drift {drift} rad");

    // Negative frequency and an awkward ratio: compare against the f64 rational model.
    let mut nco = Nco::new(-7_777.125, 2_400_000.0);
    nco.advance(N);
    let cycles = (-7_777.125f64 / 2_400_000.0 * N as f64).rem_euclid(1.0);
    // f64 model itself is only good to ~1e-7 cycles at this magnitude
    assert!(circ(nco.phase_rad(), cycles * TAU) < 1e-5);

    // The mixer output phase tracks the exact phase (rotator re-derived from the NCO).
    let mut m = Mixer::new(12_345.687_5, 48_000.0, 1.0);
    let one = Complex32::new(1.0, 0.0);
    let mut worst = 0.0f64;
    for n in 0..2_000_000u64 {
        let y = m.mix(one);
        let got = -(f64::from(y.im)).atan2(f64::from(y.re));
        worst = worst.max(circ(got, exact_rad(n)));
    }
    // f32 output quantization (~6e-8) dominates
    assert!(worst < 1e-6, "mixer phase error {worst}");
}

/// Level (dBFS) of the strongest bin in the zoomed spectrum of one complex tone.
fn zoom_max_db(fs: f64, center: f64, span: f64, n: u32, off_from_zoom: f64, len: usize) -> f32 {
    let cfg = zoomed(n, Window::BlackmanHarris, center, span);
    let mut an = Analyzer::new(cfg, &info_complex(fs, 0.0)).unwrap();
    let x = ctone(center + off_from_zoom, fs, 1.0, len);
    let out = an.push(&complex_block(fs, 0.0, x));
    last_power(&out)
        .data
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max)
}

#[test]
fn z03_alias_rejection_at_least_70db_at_decimated_band_edge() {
    const FS: f64 = 48_000.0;
    // (zoom centre, span, fft size, input length): single-stage /48 and multistage /480 (2·2·2·60)
    for (center, span, n, len) in [
        (5_000.0, 1_000.0, 256u32, 40_000usize),
        (0.0, 100.0, 256, 300_000),
    ] {
        let fs_out = {
            let a = Analyzer::new(
                zoomed(n, Window::Rect, center, span),
                &info_complex(FS, 0.0),
            )
            .unwrap();
            a.zoom_plan().unwrap().fs_out
        };
        let reference = zoom_max_db(FS, center, span, n, 0.1 * fs_out, len);
        // off-bin tone: Blackman-Harris scalloping is up to ~0.8 dB
        assert!(reference.abs() < 1.0, "in-band tone reads {reference} dBFS");
        // At the band edge and beyond (tones there alias into the displayed band).
        let mut offsets = vec![0.5, 0.52, 0.6, 0.75, 1.0, 1.5, 2.5];
        offsets.extend([-0.5, -0.55, -1.0]);
        let mut hz: Vec<f64> = offsets.iter().map(|k| k * fs_out).collect();
        // Aliases of the early /2 stages (48k → 24k → 12k → 6k) and far out-of-band tones.
        hz.extend([
            6_000.0 + 7.0,
            12_000.0 - 3.0,
            -12_000.0 + 11.0,
            20_000.0,
            -18_000.0,
        ]);
        let mut worst = f32::NEG_INFINITY;
        for off in hz {
            if (center + off).abs() >= FS / 2.0 {
                continue;
            }
            let level = zoom_max_db(FS, center, span, n, off, len);
            worst = worst.max(level);
            assert!(
                reference - level >= 70.0,
                "span {span}: tone at +{off} Hz reads {level} dB (ref {reference})"
            );
        }
        println!(
            "Z-03: span {span} Hz (fs_out {fs_out}): worst alias {:.1} dB below the in-band tone",
            reference - worst
        );
    }
}

#[test]
fn z04_zoom_boundaries_rejected_by_analyzer() {
    let info = info_real(48_000.0, 1);
    for (c, s) in [
        (10_000.0, 0.0),
        (10_000.0, -5.0),
        (10_000.0, 48_001.0),
        (24_001.0, 100.0),
        (f64::NAN, 100.0),
        (1_000.0, f64::INFINITY),
    ] {
        let cfg = zoomed(1024, Window::Hann, c, s);
        assert!(
            matches!(Analyzer::new(cfg.clone(), &info), Err(ConfigError::Zoom(_))),
            "{c}:{s}"
        );
        let mut a = Analyzer::new(plain(1024, Window::Hann), &info).unwrap();
        assert!(matches!(a.reconfigure(cfg), Err(ConfigError::Zoom(_))));
        assert!(!a.zoom_active(), "a rejected reconfigure leaves zoom off");
    }
    // span == fs → decimation 1 (mix only); complex band edge inclusive
    let a = Analyzer::new(zoomed(1024, Window::Hann, 0.0, 48_000.0), &info).unwrap();
    assert_eq!(a.zoom_plan().unwrap().decimation, 1);
    let cx = info_complex(2.4e6, 100e6);
    assert!(Analyzer::new(zoomed(1024, Window::Hann, 101.2e6, 10e3), &cx).is_ok());
    assert!(Analyzer::new(zoomed(1024, Window::Hann, 101.21e6, 10e3), &cx).is_err());
    // the RTL-SDR example from plan §10: 2.4 MS/s, span 10 kHz → /240, 2.44 Hz bins at N 4096
    let a = Analyzer::new(zoomed(4096, Window::Hann, 100.1e6, 10e3), &cx).unwrap();
    let z = a.zoom_plan().unwrap();
    assert_eq!(z.decimation, 240);
    assert!((z.fs_out / 4096.0 - 2.441).abs() < 1e-3);
}

#[test]
fn zoom_reconfigure_in_and_out_does_not_leak_state() {
    const FS: f64 = 48_000.0;
    let info = info_real(FS, 1);
    let x = sine(3_000.0, FS, 0.7, 60_000);
    let block = |seq: u64, start: u64, d: &[f32]| real_block(seq, start, FS, 1, d.to_vec());

    // zoom A, then switch to zoom B: frames must equal a fresh analyzer started at the switch.
    let za = zoomed(256, Window::Hann, 2_000.0, 1_000.0);
    let zb = zoomed(256, Window::Hann, 3_000.0, 500.0);
    let mut a = Analyzer::new(za, &info).unwrap();
    a.push(&block(0, 0, &x[..30_000]));
    a.reconfigure(zb.clone()).unwrap();
    let got = a.push(&block(1, 30_000, &x[30_000..]));
    let mut fresh = Analyzer::new(zb, &info).unwrap();
    fresh.push(&block(0, 0, &[])); // no samples: just binds the source
    let want = fresh.push(&block(1, 30_000, &x[30_000..]));
    let data = |f: &[SpectrumFrame]| -> Vec<Vec<f32>> {
        of_kind(f, FrameKind::PowerDb)
            .iter()
            .map(|p| p.data.clone())
            .collect()
    };
    assert!(!data(&want).is_empty());
    assert_eq!(data(&got), data(&want), "zoom A state leaked into zoom B");
    let p = last_power(&got);
    assert_eq!(p.f_start_hz, 3_000.0 - 250.0);

    // leave zoom: buffered decimated samples are discarded, frames are the full real band
    a.reconfigure(plain(256, Window::Hann)).unwrap();
    assert!(!a.zoom_active());
    assert!(
        a.push(&block(2, 60_000, &x[..128])).is_empty(),
        "ring was cleared"
    );
    let out = a.push(&block(3, 60_128, &x[128..256]));
    let p = last_power(&out);
    assert!(!p.complex_source && !p.fftshifted);
    assert_eq!(p.f_start_hz, 0.0);
    assert_eq!(p.f_step_hz, FS / 256.0);
    assert_eq!(p.data.len(), 129);

    // a non-zoom reconfigure (fft size) keeps the zoom chain running
    let mut a = Analyzer::new(zoomed(256, Window::Hann, 2_000.0, 1_000.0), &info).unwrap();
    a.push(&block(0, 0, &x[..20_000]));
    a.reconfigure(zoomed(512, Window::Hann, 2_000.0, 1_000.0))
        .unwrap();
    let out = a.push(&block(1, 20_000, &x[20_000..]));
    assert_eq!(last_power(&out).data.len(), 512);
}

#[test]
fn zoom_complex_source_frames_and_full_scale() {
    const FS: f64 = 2.4e6;
    const CENTER: f64 = 100e6;
    let tone = 100_012_345.25;
    let mut cfg = zoomed(1024, Window::Hann, 100.01e6, 10e3);
    cfg.peaks = 1;
    let mut a = Analyzer::new(cfg, &info_complex(FS, CENTER)).unwrap();
    let fs_out = a.zoom_plan().unwrap().fs_out;
    let x = ctone(tone - CENTER, FS, 1.0, 1024 * 240 + 20_000);
    let out = a.push(&complex_block(FS, CENTER, x));
    let p = last_power(&out);
    assert_eq!(p.f_start_hz, 100.01e6 - fs_out / 2.0);
    let pk = of_kind(&out, FrameKind::Peaks).into_iter().last().unwrap();
    let hz = pk.peak_hz(0).unwrap();
    assert!((hz - tone).abs() < 0.5, "peak {hz}");
    assert!(pk.data[1].abs() < 1.5, "level {}", pk.data[1]);
}
