mod common;
use common::*;
use sa_core::*;
use sa_dsp::Analyzer;

const FS: f64 = 48_000.0;

fn run(spec: BandSpec) -> (SpectrumFrame, SpectrumFrame) {
    let n = 4096usize;
    let mut cfg = plain(n as u32, Window::Hann);
    cfg.bands = Some(spec);
    let data: Vec<f32> = sine(1000.0, FS, 0.5, n)
        .iter()
        .zip(sine(7300.0, FS, 0.2, n))
        .enumerate()
        .map(|(i, (a, b))| a + b + 0.01 * ((i * 7919 % 101) as f32 / 101.0 - 0.5))
        .collect();
    let mut a = Analyzer::new(cfg, &info_real(FS, 1)).unwrap();
    let out = a.push(&real_block(0, 0, FS, 1, data));
    (
        of_kind(&out, FrameKind::PowerDb)[0].clone(),
        of_kind(&out, FrameKind::BandsDb)[0].clone(),
    )
}

fn check(p: &SpectrumFrame, b: &SpectrumFrame, edges: &[f64]) {
    assert_eq!(b.data.len() + 1, edges.len());
    let mut total_bins = 0.0;
    let mut total_bands = 0.0;
    for (k, w) in edges.windows(2).enumerate() {
        let s: f64 = p
            .data
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                let f = p.f_start_hz + *i as f64 * p.f_step_hz;
                f >= w[0] && f < w[1]
            })
            .map(|(_, d)| lin(*d))
            .sum();
        if s > 0.0 {
            let got = lin(b.data[k]);
            assert!(((got - s) / s).abs() < 1e-5, "band {k}: {got} vs {s}");
        }
        total_bins += s;
        total_bands += lin(b.data[k]);
    }
    assert!(((total_bins - total_bands) / total_bins).abs() < 1e-5);
}

#[test]
fn d09_octave_bands() {
    let (p, b) = run(BandSpec::Octave);
    let edges = b.band_edges_hz.clone().expect("octave edges");
    assert_eq!(b.f_step_hz, 0.0);
    assert!(edges.len() >= 9);
    // IEC base-10 1 kHz octave centre lies in some band.
    assert!(edges.windows(2).any(|w| w[0] < 1000.0 && w[1] > 1000.0));
    check(&p, &b, &edges);
}

#[test]
fn d09_third_octave_bands() {
    let (p, b) = run(BandSpec::ThirdOctave);
    let edges = b.band_edges_hz.clone().unwrap();
    assert!(edges.len() >= 28);
    // centre of 1 kHz band = sqrt(lo*hi) = 1000
    let k = edges
        .windows(2)
        .position(|w| w[0] < 1000.0 && w[1] > 1000.0)
        .unwrap();
    assert!(((edges[k] * edges[k + 1]).sqrt() - 1000.0).abs() < 1e-6);
    check(&p, &b, &edges);
}

#[test]
fn d09_custom_edges() {
    let e = vec![0.0, 500.0, 1500.0, 7000.0, 8000.0, 24_001.0];
    let (p, b) = run(BandSpec::Edges { hz: e.clone() });
    assert_eq!(b.band_edges_hz.as_deref(), Some(&e[..]));
    check(&p, &b, &e);
    assert!(b.data[1] > b.data[0] && b.data[3] > b.data[2]);
}

#[test]
fn d09_linear_bands() {
    let (p, b) = run(BandSpec::Linear { count: 16 });
    assert!(b.band_edges_hz.is_none());
    assert_eq!(b.data.len(), 16);
    assert!(b.f_step_hz > 0.0);
    let edges: Vec<f64> = (0..=16)
        .map(|k| b.f_start_hz + k as f64 * b.f_step_hz)
        .collect();
    check(&p, &b, &edges);
}
