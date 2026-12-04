mod common;

use common::{complex_data, drain, real_data};
use sa_ingest::{SourceError, SourceKind, list_sources, open_source};

#[test]
fn i01_chirp_blocks_contiguous() {
    let mut s = open_source("gen:chirp?f=20&f1=20000&fs=48000&dur=1").unwrap();
    assert_eq!(s.info().kind, SourceKind::Generator);
    assert_eq!(s.info().duration_s, Some(1.0));
    let blocks = drain(s.as_mut(), 4096);
    let (ch, data) = real_data(&blocks);
    assert_eq!(ch, 1);
    assert_eq!(data.len(), 48_000);
    assert!(data.iter().all(|v| v.is_finite() && v.abs() <= 0.5 + 1e-6));
    // Monotonic t0, last block ends at 1 s.
    assert!(blocks.windows(2).all(|w| w[1].t0_ns > w[0].t0_ns));
    // Sweep: zero crossings in the last 10 ms far exceed those in the first 10 ms.
    let zc = |x: &[f32]| {
        x.windows(2)
            .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
            .count()
    };
    assert!(zc(&data[47_520..]) > 10 * zc(&data[..480]).max(1));
    assert!(s.read(4096).unwrap().is_none(), "stays at end");
}

#[test]
fn i01_sine_frequency_and_amplitude() {
    let mut s = open_source("gen:sine?f=1000&fs=48000&amp=0.25&dur=1").unwrap();
    let (_, d) = real_data(&drain(s.as_mut(), 1000));
    let zc = d
        .windows(2)
        .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
        .count();
    assert!((1998..=2002).contains(&zc), "zero crossings {zc}");
    let peak = d.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!((peak - 0.25).abs() < 1e-3, "peak {peak}");
}

#[test]
fn i01_iq_tone_rotates_at_f() {
    let mut s = open_source("gen:sine?f=100e3&fs=2.4M&iq=1&fc=100M&dur=0.001").unwrap();
    assert!(s.info().complex);
    assert_eq!(s.info().center_hz, 100e6);
    let blocks = drain(s.as_mut(), 512);
    assert!(blocks.iter().all(|b| b.center_hz == 100e6));
    let z = complex_data(&blocks);
    assert_eq!(z.len(), 2400);
    let want = std::f32::consts::TAU * 100e3 / 2.4e6;
    for w in z.windows(2) {
        let d = (w[1] * w[0].conj()).arg();
        assert!((d - want).abs() < 1e-3, "phase step {d} vs {want}");
    }
}

#[test]
fn i01_deterministic_by_seed() {
    let run = |uri: &str| {
        let mut s = open_source(uri).unwrap();
        real_data(&drain(s.as_mut(), 333)).1
    };
    let a = run("gen:noise?seed=7&dur=0.1");
    let b = run("gen:noise?seed=7&dur=0.1");
    let c = run("gen:noise?seed=8&dur=0.1");
    assert_eq!(a, b, "same seed must be bit-identical");
    assert_ne!(a, c);
    // Block size must not change the stream.
    let mut s = open_source("gen:fsk?seed=3&dur=0.05").unwrap();
    let x = real_data(&drain(s.as_mut(), 7)).1;
    let mut s = open_source("gen:fsk?seed=3&dur=0.05").unwrap();
    let y = real_data(&drain(s.as_mut(), 4096)).1;
    assert_eq!(x, y);
}

#[test]
fn i01_every_kind_real_and_complex() {
    for kind in [
        "sine",
        "chirp",
        "noise",
        "multitone",
        "am",
        "fm",
        "fsk",
        "qpsk",
    ] {
        for iq in [0, 1] {
            let uri = format!("gen:{kind}?fs=48000&iq={iq}&dur=0.05&seed=1");
            let mut s = open_source(&uri).unwrap();
            let blocks = drain(s.as_mut(), 1024);
            let n: usize = blocks.iter().map(|b| b.samples.frames()).sum();
            assert_eq!(n, 2400, "{uri}");
            if iq == 1 {
                let z = complex_data(&blocks);
                assert!(
                    z.iter().all(|c| c.re.is_finite() && c.im.is_finite()),
                    "{uri}"
                );
                assert!(z.iter().any(|c| c.norm() > 1e-3), "{uri} silent");
            } else {
                let (_, d) = real_data(&blocks);
                assert!(d.iter().all(|v| v.is_finite()), "{uri}");
                assert!(d.iter().any(|v| v.abs() > 1e-3), "{uri} silent");
            }
        }
    }
}

#[test]
fn i01_infinite_generator_bounded_blocks() {
    let mut s = open_source("gen:sine").unwrap();
    assert_eq!(s.info().duration_s, None);
    for i in 0..5 {
        let b = s.read(usize::MAX).unwrap().unwrap();
        assert_eq!(b.seq, i);
        assert!(b.samples.frames() <= sa_ingest::MAX_BLOCK_SAMPLES);
    }
}

#[test]
fn i01_bad_generator_uris() {
    assert!(matches!(
        open_source("gen:bogus"),
        Err(SourceError::Unsupported(_))
    ));
    assert!(matches!(
        open_source("gen:sine?fs=0"),
        Err(SourceError::Malformed(_))
    ));
    assert!(matches!(
        open_source("gen:sine?fs=1e12"),
        Err(SourceError::Limit { .. })
    ));
    assert!(matches!(
        open_source("gen:sine?fz=1"),
        Err(SourceError::Malformed(_))
    ));
    assert!(matches!(
        open_source("gen:sine?f=abc"),
        Err(SourceError::Malformed(_))
    ));
    assert!(matches!(
        open_source("gen:sine?dur=-1"),
        Err(SourceError::Malformed(_))
    ));
    assert!(matches!(
        open_source("gen:sine?iq=2"),
        Err(SourceError::Malformed(_))
    ));
    assert!(matches!(
        open_source("nope:x"),
        Err(SourceError::Unsupported(_))
    ));
}

#[test]
fn list_sources_has_generator_presets() {
    let l = list_sources();
    let gens: Vec<_> = l
        .iter()
        .filter(|i| i.kind == SourceKind::Generator)
        .collect();
    assert_eq!(gens.len(), 8);
    for g in gens {
        // Every preset id is itself an openable URI.
        let s = open_source(&g.id).unwrap();
        assert_eq!(s.info().sample_rate, g.sample_rate);
    }
}

#[test]
fn feature_gated_schemes_report_unsupported() {
    #[cfg(not(feature = "audio"))]
    assert!(matches!(
        open_source("audio:default"),
        Err(SourceError::Unsupported(_))
    ));
    #[cfg(not(feature = "sdr"))]
    assert!(matches!(
        open_source("soapy:driver=rtlsdr"),
        Err(SourceError::Unsupported(_))
    ));
    assert!(matches!(
        open_source("stdin:wat"),
        Err(SourceError::Unsupported(_))
    ));
}
