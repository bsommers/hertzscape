mod common;
use common::*;
use sa_core::*;
use sa_dsp::{Analyzer, decimate_max};

const FS: f64 = 48_000.0;

fn single_power(cfg: AnalyzerConfig, data: Vec<f32>) -> SpectrumFrame {
    let mut a = Analyzer::new(cfg, &info_real(FS, 1)).unwrap();
    let out = a.push(&real_block(0, 0, FS, 1, data));
    of_kind(&out, FrameKind::PowerDb)[0].clone()
}

#[test]
fn d01_sine_peak_bin_and_level() {
    let n = 4096;
    let f = single_power(plain(n, Window::Hann), sine(1000.0, FS, 1.0, n as usize));
    assert_eq!(f.data.len(), n as usize / 2 + 1);
    assert_eq!(f.f_start_hz, 0.0);
    assert!((f.f_step_hz - FS / n as f64).abs() < 1e-9);
    assert!(!f.complex_source && !f.fftshifted);
    let pk = argmax(&f.data);
    let expect = (1000.0 * n as f64 / FS).round() as i64;
    assert!((pk as i64 - expect).abs() <= 1, "peak bin {pk} vs {expect}");
    // Bin-centred tone reads 0 dBFS with coherent-gain correction.
    let bin_freq = 85.0 * FS / n as f64;
    let f2 = single_power(plain(n, Window::Hann), sine(bin_freq, FS, 1.0, n as usize));
    let pk2 = argmax(&f2.data);
    assert_eq!(pk2, 85);
    assert!(f2.data[pk2].abs() < 0.1, "level {}", f2.data[pk2]);
}

#[test]
fn d01_all_windows_coherent_gain() {
    let n = 1024u32;
    let bin_freq = 100.0 * FS / n as f64;
    for w in [
        Window::Rect,
        Window::Hann,
        Window::Hamming,
        Window::Blackman,
        Window::BlackmanHarris,
        Window::FlatTop,
        Window::Kaiser { beta: 8.6 },
    ] {
        let f = single_power(plain(n, w), sine(bin_freq, FS, 1.0, n as usize));
        assert_eq!(argmax(&f.data), 100, "{w:?}");
        assert!(f.data[100].abs() < 0.1, "{w:?}: {}", f.data[100]);
    }
    // FlatTop is accurate even off-bin.
    let f = single_power(
        plain(n, Window::FlatTop),
        sine(100.5 * FS / n as f64, FS, 1.0, n as usize),
    );
    assert!(f.data[argmax(&f.data)].abs() < 0.1);
}

#[test]
fn d01_db_ref_offsets_level() {
    let n = 1024u32;
    let mut cfg = plain(n, Window::Hann);
    cfg.db_ref = 10.0;
    let f = single_power(cfg, sine(100.0 * FS / n as f64, FS, 1.0, n as usize));
    assert!((f.data[100] + 10.0).abs() < 0.1);
}

#[test]
fn d02_two_tones_resolved() {
    let n = 4096usize;
    let a = sine(1000.0, FS, 1.0, n);
    let b = sine(1200.0, FS, 1.0, n);
    let data: Vec<f32> = a.iter().zip(&b).map(|(x, y)| 0.5 * (x + y)).collect();
    let f = single_power(plain(n as u32, Window::BlackmanHarris), data);
    let bin = |hz: f64| (hz * n as f64 / FS).round() as usize;
    let (b1, b2) = (bin(1000.0), bin(1200.0));
    let p1 = f.data[b1 - 2..=b1 + 2]
        .iter()
        .cloned()
        .fold(f32::MIN, f32::max);
    let p2 = f.data[b2 - 2..=b2 + 2]
        .iter()
        .cloned()
        .fold(f32::MIN, f32::max);
    let valley = f.data[b1 + 3..b2 - 3]
        .iter()
        .cloned()
        .fold(f32::MAX, f32::min);
    assert!(
        p1 - valley >= 40.0 && p2 - valley >= 40.0,
        "{p1} {p2} {valley}"
    );
}

#[test]
fn d07_dc_zero_impulse_are_finite() {
    let n = 256usize;
    let cfg = plain(n as u32, Window::Hann);
    for data in [vec![0.5f32; n], vec![0.0; n], {
        let mut v = vec![0.0; n];
        v[n / 2] = 1.0;
        v
    }] {
        let f = single_power(cfg.clone(), data);
        assert!(f.data.iter().all(|x| x.is_finite() && *x >= cfg.db_floor));
    }
    let z = single_power(cfg.clone(), vec![0.0; n]);
    assert!(z.data.iter().all(|x| *x == cfg.db_floor));
    let dc = single_power(cfg.clone(), vec![0.5; n]);
    assert_eq!(argmax(&dc.data), 0);
}

#[test]
fn d08_nan_inf_sanitized_and_counted() {
    let n = 256usize;
    let mut a = Analyzer::new(plain(n as u32, Window::Hann), &info_real(FS, 1)).unwrap();
    let mut data = sine(1000.0, FS, 0.5, n);
    data[3] = f32::NAN;
    data[10] = f32::INFINITY;
    data[20] = f32::NEG_INFINITY;
    let out = a.push(&real_block(0, 0, FS, 1, data));
    let f = of_kind(&out, FrameKind::PowerDb)[0];
    assert!(f.data.iter().all(|x| x.is_finite()));
    assert_eq!(a.stats().sanitized_samples, 3);
    // complex too
    let mut c = Analyzer::new(plain(64, Window::Rect), &info_complex(1e6, 0.0)).unwrap();
    let mut v = vec![Complex32::new(0.1, 0.0); 64];
    v[0] = Complex32::new(f32::NAN, 0.0);
    let out = c.push(&Block {
        seq: 0,
        t0_ns: 0,
        sample_rate: 1e6,
        center_hz: 0.0,
        samples: Samples::Complex(v),
    });
    assert!(out.iter().all(|f| f.data.iter().all(|x| x.is_finite())));
    assert_eq!(c.stats().sanitized_samples, 1);
}

#[test]
fn stft_across_block_boundaries_matches_single_block() {
    let n = 512usize;
    let data = sine(3000.0, FS, 0.7, n);
    let whole = single_power(plain(n as u32, Window::Hann), data.clone());
    let mut a = Analyzer::new(plain(n as u32, Window::Hann), &info_real(FS, 1)).unwrap();
    let mut got = vec![];
    let mut start = 0usize;
    for (seq, len) in [100usize, 1, 300, 111].iter().enumerate() {
        got.extend(a.push(&real_block(
            seq as u64,
            start as u64,
            FS,
            1,
            data[start..start + len].to_vec(),
        )));
        start += len;
    }
    let p = of_kind(&got, FrameKind::PowerDb);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].data, whole.data);
    assert_eq!(a.stats().dropped_blocks, 0);
}

#[test]
fn overlap_produces_more_frames() {
    let n = 256u32;
    let mut cfg = plain(n, Window::Hann);
    cfg.overlap = 0.75;
    cfg.output_rate_hz = 240.0;
    // fs low enough that every hop is allowed by the rate limit: hop=64 samples @ 6400 Hz = 10 ms.
    let fs = 6400.0;
    let mut a = Analyzer::new(cfg, &info_real(fs, 1)).unwrap();
    let out = a.push(&real_block(0, 0, fs, 1, sine(500.0, fs, 0.5, 256 + 64 * 4)));
    assert_eq!(of_kind(&out, FrameKind::PowerDb).len(), 5);
}

#[test]
fn rate_limit_on_source_clock_and_seq_and_t_ns() {
    let n = 64u32;
    let mut cfg = plain(n, Window::Hann);
    cfg.output_rate_hz = 10.0;
    let fs = 6400.0; // 100 FFTs per second of source time
    let mut a = Analyzer::new(cfg, &info_real(fs, 1)).unwrap();
    let mut frames = vec![];
    for s in 0..20u64 {
        // 2 seconds of source time in 0.1 s blocks
        frames.extend(a.push(&real_block(s, s * 640, fs, 1, sine(400.0, fs, 0.5, 640))));
    }
    let p = of_kind(&frames, FrameKind::PowerDb);
    assert!(p.len() >= 19 && p.len() <= 21, "{} frames", p.len());
    for (i, f) in p.iter().enumerate() {
        assert_eq!(f.seq, i as u64);
    }
    for w in p.windows(2) {
        assert!(w[1].t_ns > w[0].t_ns);
        assert!(w[1].t_ns - w[0].t_ns >= 90_000_000);
    }
    // first frame ends at sample 63
    let expect = (63.0 * 1e9 / fs) as u64;
    assert!(
        (p[0].t_ns as i64 - expect as i64).abs() <= 1,
        "{}",
        p[0].t_ns
    );
    assert_eq!(a.stats().frames_out, frames.len() as u64);
}

#[test]
fn seq_gaps_count_dropped_blocks() {
    let mut a = Analyzer::new(plain(64, Window::Hann), &info_real(FS, 1)).unwrap();
    for seq in [0u64, 1, 5, 6, 10] {
        a.push(&real_block(seq, seq * 10, FS, 1, vec![0.0; 10]));
    }
    assert_eq!(a.stats().dropped_blocks, 3 + 3);
}

#[test]
fn multichannel_real_streams_per_channel() {
    let n = 256usize;
    let l = sine(100.0 * FS / n as f64, FS, 1.0, n);
    let r = sine(30.0 * FS / n as f64, FS, 1.0, n);
    let data: Vec<f32> = l.iter().zip(&r).flat_map(|(a, b)| [*a, *b]).collect();
    let mut a = Analyzer::new(plain(n as u32, Window::Hann), &info_real(FS, 2)).unwrap();
    let out = a.push(&real_block(0, 0, FS, 2, data));
    let p = of_kind(&out, FrameKind::PowerDb);
    assert_eq!(p.len(), 2);
    let s0 = p.iter().find(|f| f.stream_id == 0).unwrap();
    let s1 = p.iter().find(|f| f.stream_id == 1).unwrap();
    assert_eq!(argmax(&s0.data), 100);
    assert_eq!(argmax(&s1.data), 30);
}

#[test]
fn peaks_parabolic_interpolation() {
    let n = 1024u32;
    let mut cfg = plain(n, Window::Hann);
    cfg.peaks = 2;
    let step = FS / n as f64;
    let a1 = sine(100.3 * step, FS, 1.0, n as usize);
    let a2 = sine(300.0 * step, FS, 0.1, n as usize);
    let data: Vec<f32> = a1.iter().zip(&a2).map(|(x, y)| x + y).collect();
    let mut a = Analyzer::new(cfg, &info_real(FS, 1)).unwrap();
    let out = a.push(&real_block(0, 0, FS, 1, data));
    let pk = of_kind(&out, FrameKind::Peaks)[0];
    assert_eq!(pk.data.len(), 4);
    assert!(
        (pk.data[0] as f64 - 100.3 * step).abs() < 0.1 * step,
        "{}",
        pk.data[0]
    );
    assert!(pk.data[1] > -1.0 && pk.data[1] < 0.5);
    assert!((pk.data[2] as f64 - 300.0 * step).abs() < 0.05 * step);
    assert!((pk.data[3] + 20.0).abs() < 0.5);
}

#[test]
fn emit_time_samples_bounded() {
    for n in [256u32, 65536] {
        let mut cfg = plain(n, Window::Hann);
        cfg.emit_time = true;
        cfg.emit_iq = true; // ignored for real sources
        let mut a = Analyzer::new(cfg, &info_real(FS, 1)).unwrap();
        let data = sine(1000.0, FS, 0.5, n as usize);
        let out = a.push(&real_block(0, 0, FS, 1, data.clone()));
        let t = of_kind(&out, FrameKind::TimeSamples);
        assert_eq!(t.len(), 1);
        assert!(t[0].data.len() <= 2048 && !t[0].data.is_empty());
        if n == 256 {
            assert_eq!(t[0].data, data);
        }
        assert!(of_kind(&out, FrameKind::IqPoints).is_empty());
    }
}

#[test]
fn decimate_max_is_max_hold() {
    let v = [1.0, 5.0, 2.0, 3.0, -1.0, 0.0, 9.0, 4.0];
    assert_eq!(decimate_max(&v, 4), vec![5.0, 3.0, 0.0, 9.0]);
    assert_eq!(decimate_max(&v, 1), vec![9.0]);
    assert_eq!(decimate_max(&v, 8), v.to_vec());
    assert_eq!(decimate_max(&v, 100), v.to_vec());
    assert!(decimate_max(&v, 0).is_empty());
    assert!(decimate_max(&[], 4).is_empty());
    let d = decimate_max(&v, 3);
    assert_eq!(d.len(), 3);
    assert_eq!(d.iter().cloned().fold(f32::MIN, f32::max), 9.0);
}

#[test]
fn reconfigure_validates_and_applies() {
    let mut a = Analyzer::new(plain(256, Window::Hann), &info_real(FS, 1)).unwrap();
    let mut bad = plain(256, Window::Hann);
    bad.fft_size = 100;
    assert_eq!(a.reconfigure(bad), Err(ConfigError::FftSize(100)));
    a.reconfigure(plain(128, Window::Hann)).unwrap();
    let out = a.push(&real_block(0, 0, FS, 1, vec![0.1; 128]));
    assert_eq!(of_kind(&out, FrameKind::PowerDb)[0].data.len(), 65);
}

#[test]
fn hostile_blocks_never_panic() {
    let mut a = Analyzer::new(AnalyzerConfig::default(), &info_real(FS, 2)).unwrap();
    let blocks = [
        real_block(0, 0, f64::NAN, 2, vec![1.0; 5]),
        real_block(1, 0, 0.0, 0, vec![1.0; 5]),
        real_block(2, 0, -5.0, 3, vec![]),
        real_block(u64::MAX, u64::MAX, 1e300, 7, vec![f32::NAN; 77]),
        Block {
            seq: 0,
            t0_ns: 0,
            sample_rate: FS,
            center_hz: f64::INFINITY,
            samples: Samples::Complex(vec![Complex32::new(f32::INFINITY, 1.0); 9000]),
        },
    ];
    for b in &blocks {
        let _ = a.push(b);
    }
}

#[test]
fn d11_scalar_backend_matches_auto_and_survives_reconfigure() {
    use sa_core::{AnalyzerConfig, Averaging, Block, FrameKind, Samples, SourceInfo, SourceKind};
    use sa_dsp::{Analyzer, FftBackend};
    let info = SourceInfo {
        id: "t".into(),
        kind: SourceKind::Generator,
        sample_rate: 48_000.0,
        center_hz: 0.0,
        channels: 1,
        complex: false,
        seekable: false,
        duration_s: None,
    };
    let cfg = AnalyzerConfig {
        fft_size: 2048,
        averaging: Averaging::None,
        emit_time: false,
        peaks: 0,
        ..Default::default()
    };
    let data: Vec<f32> = (0..8192)
        .map(|n| (2.0 * std::f32::consts::PI * 1000.0 * n as f32 / 48_000.0).sin() * 0.5)
        .collect();
    let block = Block {
        seq: 0,
        t0_ns: 0,
        sample_rate: 48_000.0,
        center_hz: 0.0,
        samples: Samples::Real { channels: 1, data },
    };
    let run = |backend: FftBackend| {
        let mut a = Analyzer::new(cfg.clone(), &info).unwrap();
        a.set_fft_backend(backend);
        a.reconfigure(cfg.clone()).unwrap();
        assert_eq!(a.fft_backend(), backend, "backend must survive reconfigure");
        a.push(&block)
            .into_iter()
            .find(|f| f.kind == FrameKind::PowerDb)
            .unwrap()
            .data
    };
    let (auto, scalar) = (run(FftBackend::Auto), run(FftBackend::Scalar));
    let peak = auto.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    for (a, s) in auto.iter().zip(&scalar) {
        if *a > peak - 40.0 {
            assert!((a - s).abs() < 1e-3, "near-peak bins differ: {a} vs {s}");
        }
    }
}
