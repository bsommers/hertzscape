//! PR-02 / PR-03 (+ TLV 4 contract): wire v1.1 exact f64 peak frequencies.
#[path = "support/v1_0_decoder.rs"]
mod v1_0;

use sa_core::{FrameKind, SpectrumFrame};
use sa_proto::fixtures::PEAKS_F64_HZ;
use sa_proto::{
    DecodeError, EncodeError, FLAG_TLVS, TLV_PEAK_HZ_F64, VER_MINOR, decode, encode, try_encode,
};
use std::path::PathBuf;

fn fixture(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/frames");
    std::fs::read(p.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn peaks_frame(hz: &[f64]) -> SpectrumFrame {
    let data = hz.iter().flat_map(|&h| [h as f32, -6.0]).collect();
    SpectrumFrame::new(FrameKind::Peaks, data)
        .with_seq(77)
        .with_t_ns(88)
        .with_stream_id(2)
        .with_complex_source(true)
        .with_overload(true)
        .with_peak_hz_f64(Some(hz.to_vec()))
}

#[test]
fn pr02_pinned_v1_0_decoder_decodes_v1_1_frame() {
    let hz = [100_000_001.5, 99_999_998.25, 1.0e9 + 0.125];
    let f = peaks_frame(&hz);
    let b = encode(&f);
    assert_eq!(b[5], VER_MINOR);
    assert_eq!(VER_MINOR, 1);
    let old = v1_0::decode_v1_0(&b).expect("v1.0 decoder must accept a v1.1 frame");
    assert_eq!(old.kind, FrameKind::Peaks as u8);
    assert_eq!((old.seq, old.t_ns, old.stream_id), (77, 88, 2));
    assert!(old.complex_source && old.overload);
    // f32 data stays filled: old clients see the f32-rounded frequencies.
    assert_eq!(old.data, f.data);
    for (i, h) in hz.iter().enumerate() {
        assert_eq!(old.data[2 * i], *h as f32);
    }
}

#[test]
fn pr02_pinned_v1_0_decoder_decodes_golden_v1_1_fixtures() {
    for name in [
        "peaks_f64.glf",
        "peaks.glf",
        "unknown_tlv.glf",
        "bands_db_edges.glf",
    ] {
        let b = fixture(name);
        assert_eq!(b[5], 1, "{name} should be a v1.1 frame");
        let old = v1_0::decode_v1_0(&b).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let new = decode(&b).unwrap();
        assert_eq!(old.data, new.data, "{name}");
        assert_eq!(old.band_edges_hz, new.band_edges_hz, "{name}");
        assert_eq!(old.overload, new.overload, "{name}");
    }
    let old = v1_0::decode_v1_0(&fixture("peaks_f64.glf")).unwrap();
    for (i, h) in PEAKS_F64_HZ.iter().enumerate() {
        assert_eq!(old.data[2 * i], *h as f32);
    }
}

#[test]
fn pr03_v1_1_decoder_on_v1_0_frame_falls_back_to_f32() {
    let b = fixture("peaks_v1_0.glf");
    assert_eq!(b[5], 0, "fixture must be a v1.0 frame");
    let f = decode(&b).unwrap();
    assert_eq!(f.kind, FrameKind::Peaks);
    assert_eq!(f.peak_hz_f64, None);
    assert_eq!(f.peak_count(), PEAKS_F64_HZ.len());
    for (i, h) in PEAKS_F64_HZ.iter().enumerate() {
        assert_eq!(f.peak_hz(i), Some(f64::from(*h as f32)));
    }
    assert_eq!(f.peak_hz(PEAKS_F64_HZ.len()), None);
}

#[test]
fn pr03_v1_1_decoder_prefers_tlv4_when_present() {
    let f = decode(&fixture("peaks_f64.glf")).unwrap();
    assert_eq!(f.peak_hz_f64.as_deref(), Some(&PEAKS_F64_HZ[..]));
    for (i, h) in PEAKS_F64_HZ.iter().enumerate() {
        assert_eq!(f.peak_hz(i), Some(*h));
        assert_ne!(
            f64::from(f.data[2 * i]),
            *h,
            "fixture must not be f32-exact"
        );
    }
}

#[test]
fn pr03_tlv4_roundtrip_bit_exact() {
    let hz = [0.0, -1.2e6 + 1e-3, 5.999_999_999e9, f64::MIN_POSITIVE];
    let f = peaks_frame(&hz);
    assert_eq!(decode(&encode(&f)).unwrap(), f);
    let empty = SpectrumFrame::new(FrameKind::Peaks, vec![]).with_peak_hz_f64(Some(vec![]));
    assert_eq!(decode(&encode(&empty)).unwrap(), empty);
}

#[test]
fn pr03_encode_rejects_inconsistent_tlv4() {
    let mut f = peaks_frame(&[1.0, 2.0]);
    f.peak_hz_f64 = Some(vec![1.0]);
    assert_eq!(
        try_encode(&f),
        Err(EncodeError::BadPeakHz {
            got: 1,
            expected: 2
        })
    );
    let wrong_kind = peaks_frame(&[1.0]).with_kind(FrameKind::PowerDb);
    assert!(matches!(
        try_encode(&wrong_kind),
        Err(EncodeError::BadPeakHz { .. })
    ));
    // 8192 entries do not fit a u16 TLV length.
    let big = peaks_frame(&vec![1.0; 8192]);
    assert!(matches!(
        try_encode(&big),
        Err(EncodeError::BadPeakHz { .. })
    ));
    assert!(try_encode(&peaks_frame(&vec![1.0; 8191])).is_ok());
}

fn with_tlv(mut b: Vec<u8>, t: u16, body: &[u8]) -> Vec<u8> {
    b[7] |= FLAG_TLVS;
    b.extend_from_slice(&t.to_le_bytes());
    b.extend_from_slice(&(body.len() as u16).to_le_bytes());
    b.extend_from_slice(body);
    b
}

#[test]
fn pr03_decode_rejects_malformed_tlv4() {
    let base = encode(&peaks_frame(&[1.0, 2.0]).with_peak_hz_f64(None));
    let one = 1.0f64.to_le_bytes();
    let two: Vec<u8> = [1.0f64, 2.0].iter().flat_map(|v| v.to_le_bytes()).collect();
    // Right shape decodes.
    assert!(decode(&with_tlv(base.clone(), TLV_PEAK_HZ_F64, &two)).is_ok());
    // Wrong count, not a multiple of 8, duplicate, wrong kind.
    for bad in [
        with_tlv(base.clone(), TLV_PEAK_HZ_F64, &one),
        with_tlv(base.clone(), TLV_PEAK_HZ_F64, &two[..15]),
        with_tlv(
            with_tlv(base.clone(), TLV_PEAK_HZ_F64, &two),
            TLV_PEAK_HZ_F64,
            &two,
        ),
    ] {
        assert_eq!(decode(&bad), Err(DecodeError::BadTlv));
    }
    let mut power = base.clone();
    power[6] = FrameKind::PowerDb as u8;
    assert_eq!(
        decode(&with_tlv(power, TLV_PEAK_HZ_F64, &two)),
        Err(DecodeError::BadTlv)
    );
}
