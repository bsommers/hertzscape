mod common;

use common::{WavFmt, drain, fixture, real_data, tempdir, wav_bytes};
use sa_ingest::{SourceError, file::FileSource, open_source};

fn ramp(n: usize) -> Vec<f32> {
    (0..n).map(|i| (i as f32 * 0.37).sin() * 0.9).collect()
}

fn roundtrip(fmt: WavFmt, channels: u16, tol: f32) {
    let dir = tempdir();
    let p = dir.path().join("x.wav");
    let src = ramp(3000 * channels as usize);
    std::fs::write(&p, wav_bytes(fmt, channels, 44_100, &src)).unwrap();
    let mut s = open_source(&format!("file:{}", p.display())).unwrap();
    let info = s.info().clone();
    assert_eq!(info.sample_rate, 44_100.0);
    assert_eq!(info.channels, channels);
    assert!(!info.complex && info.seekable);
    assert!((info.duration_s.unwrap() - 3000.0 / 44_100.0).abs() < 1e-9);
    let (ch, got) = real_data(&drain(s.as_mut(), 1000));
    assert_eq!(ch, channels);
    assert_eq!(got.len(), src.len());
    for (a, b) in got.iter().zip(&src) {
        assert!((-1.0..=1.0).contains(a));
        assert!((a - b).abs() <= tol, "{a} vs {b}");
    }
}

#[test]
fn i02_wav_s16_mono() {
    roundtrip(WavFmt::S16, 1, 1.0 / 16_000.0);
}

#[test]
fn i02_wav_s16_stereo() {
    roundtrip(WavFmt::S16, 2, 1.0 / 16_000.0);
}

#[test]
fn i02_wav_s24_stereo() {
    roundtrip(WavFmt::S24, 2, 1.0 / 4_000_000.0);
}

#[test]
fn i02_wav_f32_mono() {
    roundtrip(WavFmt::F32, 1, 1e-7);
}

#[test]
fn i02_flac_mono_and_stereo() {
    let mut s = open_source(&format!(
        "file:{}",
        fixture("tone1k_s16_mono.flac").display()
    ))
    .unwrap();
    assert_eq!(s.info().sample_rate, 8000.0);
    assert_eq!(s.info().channels, 1);
    let (_, d) = real_data(&drain(s.as_mut(), 512));
    assert_eq!(d.len(), 2000);
    let peak = d.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!((0.45..=0.55).contains(&peak), "peak {peak}");
    // 1 kHz at 8 kHz: 2 zero crossings per 8 samples.
    let zc = d
        .windows(2)
        .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
        .count();
    assert!((480..=520).contains(&zc), "zc {zc}");

    let mut s = open_source(&format!(
        "file:{}",
        fixture("tone_s24_stereo.flac").display()
    ))
    .unwrap();
    assert_eq!(s.info().channels, 2);
    let (ch, d) = real_data(&drain(s.as_mut(), 300));
    assert_eq!(ch, 2);
    assert_eq!(d.len(), 4000);
    assert!(d.iter().all(|v| (-1.0..=1.0).contains(v)));
}

#[test]
fn i02_seek_matches_sequential_read() {
    let dir = tempdir();
    let p = dir.path().join("s.wav");
    let src = ramp(8000);
    std::fs::write(&p, wav_bytes(WavFmt::F32, 1, 8000, &src)).unwrap();
    let mut s = FileSource::open(&p).unwrap();
    use sa_ingest::Source;
    s.seek(0.5).unwrap();
    let b = s.read(100).unwrap().unwrap();
    assert_eq!(b.t0_ns, 500_000_000);
    let (_, d) = real_data(std::slice::from_ref(&b));
    assert_eq!(&d[..], &src[4000..4100]);
    assert!(s.seek(f64::NAN).is_err());
}

#[test]
fn i03_truncated_wav_is_malformed() {
    let dir = tempdir();
    let p = dir.path().join("t.wav");
    let mut w = wav_bytes(WavFmt::S16, 1, 8000, &ramp(1000));
    w.truncate(w.len() - 501);
    std::fs::write(&p, &w).unwrap();
    let r = FileSource::open(&p);
    assert!(common::is_malformed(&r), "{:?}", r.err());
}

#[test]
fn i03_header_claims_4gib_data() {
    let dir = tempdir();
    let p = dir.path().join("big.wav");
    let mut w = wav_bytes(WavFmt::S16, 1, 8000, &ramp(16));
    let n = w.len();
    w[n - 32 - 4..n - 32].copy_from_slice(&u32::MAX.to_le_bytes()); // data chunk size
    w[4..8].copy_from_slice(&u32::MAX.to_le_bytes()); // RIFF size
    std::fs::write(&p, &w).unwrap();
    let msg = common::err_msg(FileSource::open(&p));
    assert!(msg.contains("4294967295"), "{msg}");
    // Same image from memory.
    assert!(common::is_malformed(&FileSource::from_bytes(w)));
}

#[test]
fn i03_bogus_fmt_chunks() {
    let base = wav_bytes(WavFmt::S16, 1, 8000, &ramp(16));
    let patch = |off: usize, bytes: &[u8]| {
        let mut w = base.clone();
        w[off..off + bytes.len()].copy_from_slice(bytes);
        w
    };
    let cases = [
        ("fmt size 2", patch(16, &2u32.to_le_bytes())),
        ("fmt size huge", patch(16, &100_000u32.to_le_bytes())),
        ("format tag 99", patch(20, &99u16.to_le_bytes())),
        ("zero channels", patch(22, &0u16.to_le_bytes())),
        ("1000 channels", patch(22, &1000u16.to_le_bytes())),
        ("zero rate", patch(24, &0u32.to_le_bytes())),
        ("block align", patch(32, &7u16.to_le_bytes())),
        ("12 bits", patch(34, &12u16.to_le_bytes())),
        ("not wave", patch(8, b"AVI ")),
    ];
    for (name, img) in cases {
        let r = FileSource::from_bytes(img);
        assert!(
            matches!(
                r,
                Err(SourceError::Malformed(_) | SourceError::Unsupported(_))
            ),
            "{name}: {:?}",
            r.err()
        );
    }
}

#[test]
fn i03_non_audio_file_unsupported() {
    let dir = tempdir();
    let p = dir.path().join("x.wav");
    std::fs::write(&p, b"hello world, not audio").unwrap();
    assert!(matches!(
        FileSource::open(&p),
        Err(SourceError::Unsupported(_))
    ));
    assert!(matches!(
        open_source(&format!(
            "file:{}",
            dir.path().join("missing.wav").display()
        )),
        Err(SourceError::Io(_))
    ));
}
