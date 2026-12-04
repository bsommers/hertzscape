mod common;

use common::{complex_data, drain, tempdir};
use sa_core::Complex32;
use sa_ingest::raw::SampleFormat;
use sa_ingest::uri::Uri;
use sa_ingest::{Source, SourceError, open_iq, open_source};

fn encode(fmt: SampleFormat, z: &[Complex32]) -> Vec<u8> {
    let mut out = Vec::new();
    for c in z {
        for v in [c.re, c.im] {
            match fmt {
                SampleFormat::Cf32 => out.extend(v.to_le_bytes()),
                SampleFormat::Cs16 => out.extend(((v * 32768.0).round() as i16).to_le_bytes()),
                SampleFormat::Cs8 => out.push((v * 128.0).round() as i8 as u8),
                SampleFormat::Cu8 => out.push((v * 127.5 + 127.5).round() as u8),
                _ => unreachable!(),
            }
        }
    }
    out
}

fn tone(n: usize) -> Vec<Complex32> {
    (0..n)
        .map(|i| Complex32::from_polar(0.9, i as f32 * 0.1))
        .collect()
}

#[test]
fn i06_raw_iq_roundtrip_all_formats() {
    let dir = tempdir();
    for (name, fmt, tol) in [
        ("cf32", SampleFormat::Cf32, 0.0),
        ("cs16", SampleFormat::Cs16, 1.0 / 32768.0),
        ("cs8", SampleFormat::Cs8, 1.0 / 128.0),
        ("cu8", SampleFormat::Cu8, 1.0 / 127.5),
    ] {
        let z = tone(5000);
        let p = dir.path().join(format!("x.{name}"));
        std::fs::write(&p, encode(fmt, &z)).unwrap();
        let mut s =
            open_source(&format!("iq:{}?fmt={name}&fs=2.4e6&fc=100e6", p.display())).unwrap();
        let info = s.info().clone();
        assert!(info.complex && info.seekable);
        assert_eq!((info.sample_rate, info.center_hz), (2.4e6, 100e6));
        assert!((info.duration_s.unwrap() - 5000.0 / 2.4e6).abs() < 1e-12);
        let blocks = drain(s.as_mut(), 1024);
        assert!(blocks.iter().all(|b| b.center_hz == 100e6));
        let got = complex_data(&blocks);
        assert_eq!(got.len(), z.len(), "{name}");
        for (a, b) in got.iter().zip(&z) {
            assert!(
                (a.re - b.re).abs() <= tol + 1e-7 && (a.im - b.im).abs() <= tol + 1e-7,
                "{name}: {a} vs {b}"
            );
        }
    }
}

#[test]
fn i06_cu8_centering_exact() {
    let dir = tempdir();
    let p = dir.path().join("c.cu8");
    std::fs::write(&p, [0u8, 255, 127, 128]).unwrap();
    let mut s = open_source(&format!("iq:{}?fs=1M", p.display())).unwrap();
    let z = complex_data(&drain(s.as_mut(), 16));
    assert_eq!(
        z,
        vec![
            Complex32::new(-1.0, 1.0),
            Complex32::new(-0.5 / 127.5, 0.5 / 127.5)
        ]
    );
}

#[test]
fn i06_format_from_extension_and_seek() {
    let dir = tempdir();
    let p = dir.path().join("rec.cs16");
    let z = tone(1000);
    std::fs::write(&p, encode(SampleFormat::Cs16, &z)).unwrap();
    let mut s = open_source(&format!("iq:{}?fs=1000", p.display())).unwrap();
    s.seek(0.25).unwrap();
    let b = s.read(10).unwrap().unwrap();
    assert_eq!(b.t0_ns, 250_000_000);
    let got = complex_data(std::slice::from_ref(&b));
    assert!((got[0] - z[250]).norm() < 1e-4);
    // Seeking past the end clamps to the end.
    s.seek(99.0).unwrap();
    assert!(s.read(10).unwrap().is_none());
}

#[test]
fn i07_partial_trailing_sample_dropped_and_counted() {
    let dir = tempdir();
    let p = dir.path().join("t.cf32");
    let mut bytes = encode(SampleFormat::Cf32, &tone(10));
    bytes.extend([1, 2, 3]);
    std::fs::write(&p, &bytes).unwrap();
    let mut u = Uri::parse(&format!("iq:{}?fs=48000", p.display())).unwrap();
    let mut s = open_iq(&mut u).unwrap();
    let blocks = drain(&mut s, 4);
    assert_eq!(complex_data(&blocks).len(), 10);
    assert_eq!(s.partial_dropped(), 1);
    assert_eq!(s.partial_bytes_dropped(), 3);
    assert!(s.read(4).unwrap().is_none());
    assert_eq!(s.partial_dropped(), 1, "counted once");
}

#[test]
fn i07_odd_byte_count_cu8() {
    let dir = tempdir();
    let p = dir.path().join("odd.cu8");
    std::fs::write(&p, [1u8, 2, 3, 4, 5]).unwrap();
    let mut s = open_iq(&mut Uri::parse(&format!("iq:{}?fs=1", p.display())).unwrap()).unwrap();
    let z = complex_data(&drain(&mut s, 1000));
    assert_eq!(z.len(), 2);
    assert_eq!((s.partial_dropped(), s.partial_bytes_dropped()), (1, 1));
}

#[test]
fn i07_file_smaller_than_one_sample() {
    let dir = tempdir();
    let p = dir.path().join("tiny.cf32");
    std::fs::write(&p, [0u8; 7]).unwrap();
    let mut s = open_iq(&mut Uri::parse(&format!("iq:{}?fs=1", p.display())).unwrap()).unwrap();
    assert!(s.read(10).unwrap().is_none());
    assert_eq!(s.partial_bytes_dropped(), 7);
}

#[test]
fn i06_bad_iq_uris() {
    assert!(matches!(
        open_source("iq:/x.bin?fs=1"),
        Err(SourceError::Malformed(_))
    ));
    assert!(matches!(
        open_source("iq:/x.cu8"),
        Err(SourceError::Malformed(_))
    ));
    assert!(matches!(
        open_source("iq:/x.bin?fmt=cf64&fs=1"),
        Err(SourceError::Unsupported(_))
    ));
    assert!(matches!(
        open_source("iq:/nonexistent.cu8?fs=1"),
        Err(SourceError::Io(_))
    ));
}
