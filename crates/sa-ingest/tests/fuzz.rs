//! I-03/I-05/I-09 hardening: random bytes into every parser must never panic.

use std::io::Cursor;

use proptest::prelude::*;
use sa_core::{SourceInfo, SourceKind};
use sa_ingest::csv::{ColSpec, CsvSource};
use sa_ingest::file::FileSource;
use sa_ingest::raw::{EofMode, RawSource, SampleFormat, Seekable};
use sa_ingest::{Source, sigmf, wav};

fn drain(s: &mut dyn Source) {
    for _ in 0..10_000 {
        match s.read(257) {
            Ok(Some(b)) => assert!(b.samples.frames() <= 257),
            Ok(None) | Err(_) => return,
        }
    }
}

fn info() -> SourceInfo {
    SourceInfo {
        id: "mem".into(),
        kind: SourceKind::File,
        sample_rate: 1.0,
        center_hz: 0.0,
        channels: 1,
        complex: true,
        seekable: true,
        duration_s: None,
    }
}

/// A WAV header with fuzzed fields followed by fuzzed payload bytes.
fn wavish() -> impl Strategy<Value = Vec<u8>> {
    (
        any::<u32>(),
        prop_oneof![Just(16u32), Just(18), Just(40), any::<u32>()],
        prop_oneof![Just(1u16), Just(3), Just(0xFFFE), any::<u16>()],
        0u16..12,
        any::<u32>(),
        any::<u16>(),
        prop_oneof![Just(16u16), Just(24), Just(32), any::<u16>()],
        any::<u32>(),
        proptest::collection::vec(any::<u8>(), 0..2048),
    )
        .prop_map(
            |(riff, fmt_len, tag, ch, rate, align, bits, data_len, payload)| {
                let mut w = Vec::new();
                w.extend(b"RIFF");
                w.extend(riff.to_le_bytes());
                w.extend(b"WAVE");
                w.extend(b"fmt ");
                w.extend(fmt_len.to_le_bytes());
                w.extend(tag.to_le_bytes());
                w.extend(ch.to_le_bytes());
                w.extend(rate.to_le_bytes());
                w.extend(rate.wrapping_mul(align as u32).to_le_bytes());
                w.extend(align.to_le_bytes());
                w.extend(bits.to_le_bytes());
                w.extend(b"data");
                w.extend(data_len.to_le_bytes());
                w.extend(payload);
                w
            },
        )
}

proptest! {

    #[test]
    fn i03_fuzz_wav_random_bytes(mut bytes in proptest::collection::vec(any::<u8>(), 0..4096), riff in any::<bool>()) {
        if riff && bytes.len() >= 12 {
            bytes[0..4].copy_from_slice(b"RIFF");
            bytes[8..12].copy_from_slice(b"WAVE");
        }
        let len = bytes.len() as u64;
        let _ = wav::validate(&mut Cursor::new(&bytes), len);
        if let Ok(mut s) = FileSource::from_bytes(bytes) {
            drain(&mut s);
        }
    }

    #[test]
    fn i03_fuzz_wav_structured(img in wavish()) {
        let len = img.len() as u64;
        if let Ok(h) = wav::validate(&mut Cursor::new(&img), len) {
            prop_assert!(h.data_offset + h.data_len <= len);
        }
        if let Ok(mut s) = FileSource::from_bytes(img) {
            let _ = s.seek(0.001);
            drain(&mut s);
        }
    }

    #[test]
    fn i03_fuzz_flac_random_bytes(mut bytes in proptest::collection::vec(any::<u8>(), 4..4096)) {
        bytes[0..4].copy_from_slice(b"fLaC");
        if let Ok(mut s) = FileSource::from_bytes(bytes) {
            drain(&mut s);
        }
    }

    #[test]
    fn i07_fuzz_raw_iq(bytes in proptest::collection::vec(any::<u8>(), 0..4096), f in 0usize..6) {
        let fmt = [SampleFormat::Cf32, SampleFormat::Cs16, SampleFormat::Cs8, SampleFormat::Cu8, SampleFormat::F32, SampleFormat::S16][f];
        let n = bytes.len();
        let mut s = RawSource::new(Box::new(Seekable(Cursor::new(bytes))), fmt, 1, info(), EofMode::End, true);
        let mut got = 0usize;
        while let Ok(Some(b)) = s.read(100) {
            got += b.samples.frames();
        }
        prop_assert_eq!(got * fmt.sample_bytes() + s.partial_bytes_dropped() as usize, n);
    }

    #[test]
    fn i09_fuzz_sigmf_meta(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let _ = sigmf::parse_meta(&bytes);
    }

    #[test]
    fn i09_fuzz_sigmf_meta_jsonish(dt in "[a-z0-9_]{0,8}", fs in any::<f64>(), fc in any::<f64>(), junk in "[ -~]{0,64}") {
        let m = format!(r#"{{"global":{{"core:datatype":"{dt}","core:sample_rate":{fs}}},"captures":[{{"core:frequency":{fc}}}],"x":"{junk}"}}"#);
        if let Ok(meta) = sigmf::parse_meta(m.as_bytes()) {
            prop_assert!(meta.sample_rate > 0.0 && meta.sample_rate.is_finite());
        }
    }

    #[test]
    fn i05_fuzz_csv(bytes in proptest::collection::vec(any::<u8>(), 0..4096), c in 0usize..4) {
        let cols = [ColSpec::Index(c), ColSpec::Name("a".into())];
        for spec in [&cols[..1], &cols[1..]] {
            if let Ok(mut s) = CsvSource::new(Box::new(Cursor::new(bytes.clone())), spec, 10.0, "m".into()) {
                drain(&mut s);
            }
        }
    }

    #[test]
    fn i05_fuzz_csv_textish(text in "([0-9.eE+-]{0,6}[,;\t]?){0,8}(\r?\n([0-9.eE+-]{0,6}[,;\t]?){0,8}){0,32}") {
        if let Ok(mut s) = CsvSource::new(Box::new(Cursor::new(text.into_bytes())), &[ColSpec::Index(1)], 10.0, "m".into()) {
            drain(&mut s);
        }
    }

    #[test]
    fn uri_parse_never_panics(s in "\\PC{0,64}") {
        let _ = sa_ingest::uri::Uri::parse(&s);
        let _ = sa_ingest::open_source(&format!("gen:{s}"));
    }
}
