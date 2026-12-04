//! PR-01 (T13): exact f64 peak frequencies survive DSP + the GLF1 wire (TLV 4).
mod common;
use common::*;
use sa_core::*;
use sa_dsp::Analyzer;
use std::f64::consts::PI;

const FS: f64 = 2.4e6;
const CENTER: f64 = 100e6;
const N: usize = 65_536;

/// Analyze one N-sample complex tone at absolute frequency `tone_hz` (zoom off) and return the
/// Peaks frame after a GLF1 encode/decode round trip.
fn peaks_over_wire(tone_hz: f64) -> SpectrumFrame {
    let off = tone_hz - CENTER;
    let x: Vec<Complex32> = (0..N)
        .map(|i| {
            let ph = 2.0 * PI * off * i as f64 / FS;
            Complex32::new(ph.cos() as f32, ph.sin() as f32)
        })
        .collect();
    let mut cfg = plain(N as u32, Window::Hann);
    cfg.peaks = 1;
    let mut a = Analyzer::new(cfg, &info_complex(FS, CENTER)).unwrap();
    let out = a.push(&Block {
        seq: 0,
        t0_ns: 0,
        sample_rate: FS,
        center_hz: CENTER,
        samples: Samples::Complex(x),
    });
    let pk = of_kind(&out, FrameKind::Peaks)[0];
    let wire = sa_proto::decode(&sa_proto::encode(pk)).unwrap();
    assert_eq!(&wire, pk, "GLF1 round trip must be lossless");
    wire
}

#[test]
fn pr01_peak_100_000_001_5_mhz_within_half_hz_via_tlv4() {
    let tone = 100_000_001.5;
    let f = peaks_over_wire(tone);
    let exact = f
        .peak_hz_f64
        .as_ref()
        .expect("Peaks frame must carry TLV 4");
    assert_eq!(exact.len(), 1);
    assert_eq!(f.peak_hz(0), Some(exact[0]));
    let err = (exact[0] - tone).abs();
    println!("PR-01: reported {:.6} Hz, error {err:.6} Hz", exact[0]);
    assert!(err < 0.5, "TLV 4 peak {} is {err} Hz off", exact[0]);
    // The f32 copy in `data` cannot do this (f32 spacing at 1e8 Hz is 8 Hz), which is why
    // TLV 4 exists; it is still the f32 rounding of the exact value.
    assert_eq!(f.data[0], exact[0] as f32);
    assert!((f64::from(f.data[0]) - tone).abs() >= 1.0);
}

#[test]
fn pr01_offsets_across_a_bin_stay_within_interpolation_error() {
    // Parabolic-on-dB interpolation of a Hann main lobe is biased most between bins (measured
    // ≤ 0.6 Hz = 0.016 bin); the f64 path must track the tone to a small fraction of a bin
    // (36.6 Hz) at every offset.
    let step = FS / N as f64;
    for frac in [0.0, 0.1, 0.25, 0.4, 0.5] {
        let tone = CENTER + 1_000.0 * step + frac * step + 0.375;
        let f = peaks_over_wire(tone);
        let got = f.peak_hz_f64.as_ref().unwrap()[0];
        println!("PR-01 frac {frac}: error {:.4} Hz", got - tone);
        assert!(
            (got - tone).abs() < 0.025 * step,
            "frac {frac}: {got} vs {tone}"
        );
    }
}

#[test]
fn pr01_bins_and_band_edges_in_f64() {
    let c = CENTER + 0.25; // not representable next to 1e8 in f32
    let mut cfg = plain(N as u32, Window::Hann);
    cfg.bands = Some(BandSpec::Linear { count: 8 });
    let mut a = Analyzer::new(cfg, &info_complex(FS, c)).unwrap();
    let out = a.push(&Block {
        seq: 0,
        t0_ns: 0,
        sample_rate: FS,
        center_hz: c,
        samples: Samples::Complex(vec![Complex32::new(0.1, 0.0); N]),
    });
    let p = of_kind(&out, FrameKind::PowerDb)[0];
    assert_eq!(p.f_start_hz, c - FS / 2.0);
    assert_eq!(p.f_step_hz, FS / N as f64);
    let b = of_kind(&out, FrameKind::BandsDb)[0];
    assert_eq!(b.f_start_hz, c - FS / 2.0);
    assert_eq!(b.f_step_hz, FS / 8.0);
}
