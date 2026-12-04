//! PINNED GLF1 v1.0 decoder (PR-02). Do not update this file when the wire format grows:
//! it is a frozen copy of `sa_proto::decode_ext` as of wire v1.0 (before T13), with its own
//! frame type, so tests can prove that newer frames still decode on old clients.
//! It knows TLVs 1..=3 only; everything else (TLV 4 included) is skipped.
#![allow(
    dead_code,
    clippy::chunks_exact_to_as_chunks,
    clippy::manual_is_multiple_of
)]

pub const HEADER_LEN: usize = 48;
const MAX_FRAME_VALUES: u32 = 262_144;
const MAX_WS_MESSAGE: usize = 1 << 20;
const MAX_STATS_JSON: usize = 4096;

/// The v1.0 `SpectrumFrame` field set.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameV10 {
    pub seq: u64,
    pub t_ns: u64,
    pub stream_id: u16,
    pub kind: u8,
    pub f_start_hz: f64,
    pub f_step_hz: f64,
    pub data: Vec<f32>,
    pub complex_source: bool,
    pub fftshifted: bool,
    pub band_edges_hz: Option<Vec<f64>>,
    pub overload: bool,
    pub stats_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrV10 {
    Short,
    Magic,
    Version { major: u8 },
    Kind(u8),
    TooLarge { n: u64 },
    LengthMismatch,
    BadTlv,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"))
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"))
}

pub fn decode_v1_0(b: &[u8]) -> Result<FrameV10, ErrV10> {
    if b.len() < HEADER_LEN {
        return Err(ErrV10::Short);
    }
    if b.len() > MAX_WS_MESSAGE {
        return Err(ErrV10::TooLarge { n: b.len() as u64 });
    }
    if b[0..4] != *b"GLF1" {
        return Err(ErrV10::Magic);
    }
    if b[4] != 1 {
        return Err(ErrV10::Version { major: b[4] });
    }
    if !(1..=5).contains(&b[6]) {
        return Err(ErrV10::Kind(b[6]));
    }
    let kind = b[6];
    let flags = b[7];
    let n = u32_at(b, 44);
    if n > MAX_FRAME_VALUES {
        return Err(ErrV10::TooLarge { n: n as u64 });
    }
    let data_end = HEADER_LEN + 4 * n as usize;
    if b.len() < data_end {
        return Err(ErrV10::LengthMismatch);
    }
    let has_tlvs = flags & 0b100 != 0;
    if !has_tlvs && b.len() != data_end {
        return Err(ErrV10::LengthMismatch);
    }
    let data = b[HEADER_LEN..data_end]
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let mut f = FrameV10 {
        seq: u64_at(b, 12),
        t_ns: u64_at(b, 20),
        stream_id: u16_at(b, 8),
        kind,
        f_start_hz: f64::from_bits(u64_at(b, 28)),
        f_step_hz: f64::from_bits(u64_at(b, 36)),
        data,
        complex_source: flags & 1 != 0,
        fftshifted: flags & 2 != 0,
        band_edges_hz: None,
        overload: false,
        stats_json: None,
    };
    let mut seen_overload = false;
    let mut o = data_end;
    while o < b.len() {
        if b.len() - o < 4 {
            return Err(ErrV10::BadTlv);
        }
        let t = u16_at(b, o);
        let len = u16_at(b, o + 2) as usize;
        o += 4;
        if b.len() - o < len {
            return Err(ErrV10::BadTlv);
        }
        let body = &b[o..o + len];
        o += len;
        match t {
            1 => {
                if len % 8 != 0 || f.band_edges_hz.is_some() {
                    return Err(ErrV10::BadTlv);
                }
                f.band_edges_hz = Some(
                    body.chunks_exact(8)
                        .map(|c| f64::from_le_bytes(c.try_into().expect("8 bytes")))
                        .collect(),
                );
            }
            2 => {
                if len > MAX_STATS_JSON || f.stats_json.is_some() {
                    return Err(ErrV10::BadTlv);
                }
                let s = std::str::from_utf8(body).map_err(|_| ErrV10::BadTlv)?;
                f.stats_json = Some(s.to_owned());
            }
            3 => {
                if len != 1 || seen_overload {
                    return Err(ErrV10::BadTlv);
                }
                seen_overload = true;
                f.overload = body[0] != 0;
            }
            _ => {}
        }
    }
    Ok(f)
}
