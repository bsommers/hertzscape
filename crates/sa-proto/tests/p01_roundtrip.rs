//! P-01: encode/decode every FrameKind round-trips identically.
use proptest::prelude::*;
use sa_core::{FrameKind, SpectrumFrame};
use sa_proto::{decode, decode_ext, encode, encode_with_stats};

const KINDS: [FrameKind; 5] = [
    FrameKind::PowerDb,
    FrameKind::BandsDb,
    FrameKind::Peaks,
    FrameKind::TimeSamples,
    FrameKind::IqPoints,
];

fn frame(kind: FrameKind) -> SpectrumFrame {
    SpectrumFrame {
        seq: (1 << 40) + 7,
        t_ns: 1_234_567_890_123,
        stream_id: 3,
        kind,
        f_start_hz: -1.2e6,
        f_step_hz: 586.0,
        data: vec![-160.0, -3.5, 0.0, 12.25, f32::MIN_POSITIVE],
        complex_source: true,
        fftshifted: true,
        band_edges_hz: None,
        overload: false,
    }
}

/// Bitwise frame equality (NaN-safe).
fn same(a: &SpectrumFrame, b: &SpectrumFrame) -> bool {
    a.seq == b.seq
        && a.t_ns == b.t_ns
        && a.stream_id == b.stream_id
        && a.kind == b.kind
        && a.f_start_hz.to_bits() == b.f_start_hz.to_bits()
        && a.f_step_hz.to_bits() == b.f_step_hz.to_bits()
        && a.data.len() == b.data.len()
        && a.data
            .iter()
            .zip(&b.data)
            .all(|(x, y)| x.to_bits() == y.to_bits())
        && a.complex_source == b.complex_source
        && a.fftshifted == b.fftshifted
        && a.overload == b.overload
        && match (&a.band_edges_hz, &b.band_edges_hz) {
            (None, None) => true,
            (Some(x), Some(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(p, q)| p.to_bits() == q.to_bits())
            }
            _ => false,
        }
}

#[test]
fn p01_roundtrip_every_kind() {
    for k in KINDS {
        let f = frame(k);
        let bytes = encode(&f);
        assert_eq!(&bytes[0..4], b"GLF1");
        assert_eq!(bytes.len(), 48 + 4 * f.data.len());
        assert_eq!(decode(&bytes).unwrap(), f, "kind {k:?}");
    }
}

#[test]
fn p01_roundtrip_header_layout() {
    let f = frame(FrameKind::PowerDb);
    let b = encode(&f);
    assert_eq!(b[4], 1); // major
    assert_eq!(b[5], 0); // minor
    assert_eq!(b[6], 1); // kind
    assert_eq!(b[7], 0b011); // complex + fftshifted, no TLVs
    assert_eq!(u16::from_le_bytes([b[8], b[9]]), 3);
    assert_eq!(u16::from_le_bytes([b[10], b[11]]), 0);
    assert_eq!(u64::from_le_bytes(b[12..20].try_into().unwrap()), f.seq);
    assert_eq!(u64::from_le_bytes(b[20..28].try_into().unwrap()), f.t_ns);
    assert_eq!(
        f64::from_le_bytes(b[28..36].try_into().unwrap()),
        f.f_start_hz
    );
    assert_eq!(
        f64::from_le_bytes(b[36..44].try_into().unwrap()),
        f.f_step_hz
    );
    assert_eq!(u32::from_le_bytes(b[44..48].try_into().unwrap()), 5);
    assert_eq!(f32::from_le_bytes(b[52..56].try_into().unwrap()), -3.5);
}

#[test]
fn p01_roundtrip_tlvs_band_edges_overload_stats() {
    let mut f = frame(FrameKind::BandsDb);
    f.f_step_hz = 0.0;
    f.data = vec![-10.0, -20.0];
    f.band_edges_hz = Some(vec![20.0, 200.0, 2000.0]);
    f.overload = true;
    let stats = r#"{"frames_out":1,"sanitized_samples":0,"dropped_blocks":2}"#;
    let b = encode_with_stats(&f, Some(stats)).unwrap();
    assert_eq!(b[7] & 0b100, 0b100);
    let d = decode_ext(&b).unwrap();
    assert_eq!(d.frame, f);
    assert_eq!(d.stats_json.as_deref(), Some(stats));
    assert_eq!(decode(&b).unwrap(), f);
}

#[test]
fn p01_empty_data_roundtrips() {
    let mut f = frame(FrameKind::Peaks);
    f.data.clear();
    assert_eq!(decode(&encode(&f)).unwrap(), f);
}

fn arb_frame() -> impl Strategy<Value = SpectrumFrame> {
    (
        any::<u64>(),
        any::<u64>(),
        any::<u16>(),
        0usize..5,
        any::<f64>(),
        any::<f64>(),
        prop::collection::vec(any::<f32>(), 0..300),
        any::<(bool, bool, bool)>(),
        prop::option::of(prop::collection::vec(any::<f64>(), 0..40)),
    )
        .prop_map(
            |(seq, t_ns, sid, k, fs, st, data, (c, s, o), edges)| SpectrumFrame {
                seq,
                t_ns,
                stream_id: sid,
                kind: KINDS[k],
                f_start_hz: fs,
                f_step_hz: st,
                data,
                complex_source: c,
                fftshifted: s,
                band_edges_hz: edges,
                overload: o,
            },
        )
}

proptest! {
    #[test]
    fn p01_roundtrip_prop(f in arb_frame()) {
        let b = encode(&f);
        let d = decode(&b).unwrap();
        prop_assert!(same(&f, &d), "{f:?} != {d:?}");
        // Encoding is deterministic.
        prop_assert_eq!(encode(&d), b);
    }
}
