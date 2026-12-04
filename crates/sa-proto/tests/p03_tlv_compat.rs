//! P-03: unknown trailing TLVs are ignored.
use sa_core::{FrameKind, SpectrumFrame};
use sa_proto::{decode, decode_ext, encode};

fn f() -> SpectrumFrame {
    SpectrumFrame::new(FrameKind::BandsDb, vec![-1.0, -2.0])
        .with_seq(9)
        .with_t_ns(10)
        .with_stream_id(1)
        .with_band_edges(Some(vec![10.0, 100.0, 1000.0]))
}

fn push_tlv(b: &mut Vec<u8>, t: u16, body: &[u8]) {
    b[7] |= 0b100;
    b.extend_from_slice(&t.to_le_bytes());
    b.extend_from_slice(&(body.len() as u16).to_le_bytes());
    b.extend_from_slice(body);
}

#[test]
fn p03_unknown_trailing_tlv_ignored() {
    let frame = f();
    let mut b = encode(&frame);
    push_tlv(&mut b, 0x7f00, b"future extension");
    push_tlv(&mut b, 0, &[]);
    assert_eq!(decode(&b).unwrap(), frame);
}

#[test]
fn p03_unknown_tlv_between_known_ones() {
    let mut frame = f();
    frame.band_edges_hz = None;
    let mut b = encode(&frame);
    push_tlv(&mut b, 500, &[1, 2, 3]);
    push_tlv(&mut b, 3, &[1]);
    push_tlv(&mut b, 2, br#"{"a":1}"#);
    let d = decode_ext(&b).unwrap();
    assert!(d.frame.overload);
    assert_eq!(d.stats_json.as_deref(), Some(r#"{"a":1}"#));
}

#[test]
fn p03_tlv_flag_without_tlvs_ok() {
    let frame = f().with_band_edges(None);
    let mut b = encode(&frame);
    b[7] |= 0b100;
    assert_eq!(decode(&b).unwrap(), frame);
}

#[test]
fn p03_unknown_flag_bits_ignored() {
    let frame = f().with_band_edges(None);
    let mut b = encode(&frame);
    b[7] |= 0b1111_1000 & !0b100;
    b[10] = 7; // reserved
    assert_eq!(decode(&b).unwrap(), frame);
}
