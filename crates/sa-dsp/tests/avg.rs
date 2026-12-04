mod common;
use common::*;
use sa_core::*;
use sa_dsp::Analyzer;

const FS: f64 = 6400.0;
const N: usize = 64;

/// Feeds `frames` consecutive non-overlapping FFT frames; amplitude `amp(k)` for frame k.
/// Returns the dB value at the tone bin for each emitted frame.
fn run(avg: Averaging, amps: &[f64]) -> Vec<f32> {
    let mut cfg = plain(N as u32, Window::Rect);
    cfg.averaging = avg;
    cfg.output_rate_hz = 240.0; // FFT rate = 100/s < 240 -> every frame emitted
    let mut a = Analyzer::new(cfg, &info_real(FS, 1)).unwrap();
    let bin_hz = 8.0 * FS / N as f64;
    let mut out = vec![];
    for (k, amp) in amps.iter().enumerate() {
        let start = k * N;
        let data: Vec<f32> = sine(bin_hz, FS, 1.0, start + N)[start..]
            .iter()
            .map(|x| x * *amp as f32)
            .collect();
        for f in a.push(&real_block(k as u64, start as u64, FS, 1, data)) {
            if f.kind == FrameKind::PowerDb {
                out.push(f.data[8]);
            }
        }
    }
    out
}

fn db(p: f64) -> f32 {
    (10.0 * p.log10()) as f32
}

#[test]
fn d10_exponential_step() {
    let alpha = 0.25;
    let amps = [0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0];
    let got = run(Averaging::Exponential { alpha }, &amps);
    assert_eq!(got.len(), amps.len());
    // closed form on linear power: avg_k = 1 - (1-alpha)^(k-1) for k>=2 (steps start at frame 2)
    for (k, g) in got.iter().enumerate().skip(2) {
        let expect = 1.0 - (1.0 - alpha as f64).powi((k - 1) as i32);
        assert!((g - db(expect)).abs() < 0.01, "k={k} {g} vs {}", db(expect));
    }
}

#[test]
fn d10_peak_hold() {
    let got = run(Averaging::PeakHold, &[0.1, 1.0, 0.1, 0.01]);
    assert!((got[0] - db(0.01)).abs() < 0.01);
    for g in &got[1..] {
        assert!(g.abs() < 0.01, "{g}");
    }
}

#[test]
fn d10_max_decay() {
    // 10 ms per frame at 100 dB/s -> 1 dB per frame after the step falls to silence.
    let got = run(
        Averaging::MaxDecay { db_per_s: 100.0 },
        &[1.0, 0.0, 0.0, 0.0, 0.0],
    );
    for (k, g) in got.iter().enumerate() {
        assert!((g + k as f32).abs() < 0.02, "k={k} {g}");
    }
    // A louder input than the decayed value takes over immediately.
    let got = run(Averaging::MaxDecay { db_per_s: 100.0 }, &[0.1, 1.0]);
    assert!(got[1].abs() < 0.01);
}

#[test]
fn d10_none_tracks_input() {
    let got = run(Averaging::None, &[1.0, 0.1, 1.0]);
    assert!(got[0].abs() < 0.01 && (got[1] + 20.0).abs() < 0.01 && got[2].abs() < 0.01);
}
