//! `GLF1` frame codec (little-endian, 48-byte header, f32 payload, optional TLVs).
//!
//! TLV payloads (all little-endian):
//! - `1` band edges: `f64[len/8]`; `len` must be a multiple of 8.
//! - `2` source stats: UTF-8 JSON text, `len <= 4096`.
//! - `3` overload: exactly 1 byte; non-zero means overload.
//! - `4` (v1.1) exact peak frequencies: `f64[len/8]`, Peaks frames only, one per `[hz, db]` data
//!   pair in the same order (`len == 8 * (n / 2)`). The f32 `hz` values in `data` stay filled,
//!   so a v1.0 decoder (which skips TLV 4) still gets usable, f32-rounded frequencies.
//!
//! A known TLV type appearing twice is `BadTlv`. Unknown types are skipped.
//! Unknown flag bits, a non-zero `reserved` field and a higher `ver_minor` are ignored.

// Workspace MSRV is 1.85: `as_chunks` (1.88) and `is_multiple_of` (1.87) are not available there.
#![allow(clippy::chunks_exact_to_as_chunks, clippy::manual_is_multiple_of)]

use sa_core::limits::{MAX_FRAME_VALUES, MAX_WS_MESSAGE};
use sa_core::{FrameKind, SpectrumFrame};

pub const MAGIC: [u8; 4] = *b"GLF1";
pub const VER_MAJOR: u8 = 1;
/// v1.1 added TLV 4 (exact f64 peak frequencies). Decoders accept any minor version.
pub const VER_MINOR: u8 = 1;
pub const HEADER_LEN: usize = 48;
pub const FLAG_COMPLEX: u8 = 1 << 0;
pub const FLAG_FFTSHIFTED: u8 = 1 << 1;
pub const FLAG_TLVS: u8 = 1 << 2;
pub const TLV_BAND_EDGES: u16 = 1;
pub const TLV_STATS: u16 = 2;
pub const TLV_OVERLOAD: u16 = 3;
pub const TLV_PEAK_HZ_F64: u16 = 4;
pub const MAX_STATS_JSON: usize = 4096;

#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    #[error("message shorter than the 48-byte header")]
    Short,
    #[error("bad magic (expected GLF1)")]
    Magic,
    #[error("unsupported major version {major}")]
    Version { major: u8 },
    #[error("unknown frame kind {0}")]
    Kind(u8),
    /// `n` is the value count from the header, or the message length in bytes when the
    /// whole message exceeds `MAX_WS_MESSAGE`.
    #[error("too large: {n}")]
    TooLarge { n: u64 },
    #[error("message length does not match the header")]
    LengthMismatch,
    #[error("malformed TLV")]
    BadTlv,
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum EncodeError {
    #[error("{0} values exceeds MAX_FRAME_VALUES")]
    TooManyValues(usize),
    #[error("{0} band edges do not fit one TLV")]
    TooManyEdges(usize),
    /// `peak_hz_f64` is set on a non-Peaks frame, its length is not `data.len() / 2`,
    /// or it does not fit one TLV.
    #[error("peak_hz_f64 has {got} entries; expected {expected} on a Peaks frame")]
    BadPeakHz { got: usize, expected: usize },
    #[error("stats JSON is {0} bytes (max 4096)")]
    StatsTooLarge(usize),
    #[error("encoded frame is {0} bytes (max MAX_WS_MESSAGE)")]
    MessageTooLarge(usize),
}

/// A decoded frame plus the TLV data that has no home in [`SpectrumFrame`].
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    pub frame: SpectrumFrame,
    /// TLV 2, if present.
    pub stats_json: Option<String>,
}

/// Encode a frame. Panics only if the frame breaks the wire limits
/// (more than `MAX_FRAME_VALUES` values or more than 8191 band edges); use [`try_encode`]
/// when the frame comes from somewhere you do not control.
pub fn encode(f: &SpectrumFrame) -> Vec<u8> {
    try_encode(f).expect("SpectrumFrame exceeds GLF1 limits")
}

pub fn try_encode(f: &SpectrumFrame) -> Result<Vec<u8>, EncodeError> {
    encode_with_stats(f, None)
}

/// Encode a frame with an optional TLV 2 (source stats JSON, ≤ 4 KiB).
pub fn encode_with_stats(
    f: &SpectrumFrame,
    stats_json: Option<&str>,
) -> Result<Vec<u8>, EncodeError> {
    let n = f.data.len();
    if n > MAX_FRAME_VALUES as usize {
        return Err(EncodeError::TooManyValues(n));
    }
    let edges_len = match &f.band_edges_hz {
        Some(e) if e.len() * 8 > u16::MAX as usize => {
            return Err(EncodeError::TooManyEdges(e.len()));
        }
        Some(e) => 4 + e.len() * 8,
        None => 0,
    };
    let peaks_len = match &f.peak_hz_f64 {
        Some(p)
            if f.kind != FrameKind::Peaks
                || p.len() != n / 2
                || p.len() * 8 > u16::MAX as usize =>
        {
            return Err(EncodeError::BadPeakHz {
                got: p.len(),
                expected: if f.kind == FrameKind::Peaks { n / 2 } else { 0 },
            });
        }
        Some(p) => 4 + p.len() * 8,
        None => 0,
    };
    let stats_len = match stats_json {
        Some(s) if s.len() > MAX_STATS_JSON => return Err(EncodeError::StatsTooLarge(s.len())),
        Some(s) => 4 + s.len(),
        None => 0,
    };
    let overload_len = if f.overload { 5 } else { 0 };
    let tlv_len = edges_len + stats_len + overload_len + peaks_len;
    let total = HEADER_LEN + 4 * n + tlv_len;
    if total > MAX_WS_MESSAGE {
        return Err(EncodeError::MessageTooLarge(total));
    }

    let mut flags = 0u8;
    if f.complex_source {
        flags |= FLAG_COMPLEX;
    }
    if f.fftshifted {
        flags |= FLAG_FFTSHIFTED;
    }
    if tlv_len > 0 {
        flags |= FLAG_TLVS;
    }

    let mut b = Vec::with_capacity(total);
    b.extend_from_slice(&MAGIC);
    b.extend_from_slice(&[VER_MAJOR, VER_MINOR, f.kind as u8, flags]);
    b.extend_from_slice(&f.stream_id.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&f.seq.to_le_bytes());
    b.extend_from_slice(&f.t_ns.to_le_bytes());
    b.extend_from_slice(&f.f_start_hz.to_le_bytes());
    b.extend_from_slice(&f.f_step_hz.to_le_bytes());
    b.extend_from_slice(&(n as u32).to_le_bytes());
    for v in &f.data {
        b.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(edges) = &f.band_edges_hz {
        put_tlv_header(&mut b, TLV_BAND_EDGES, edges.len() * 8);
        for e in edges {
            b.extend_from_slice(&e.to_le_bytes());
        }
    }
    if let Some(s) = stats_json {
        put_tlv_header(&mut b, TLV_STATS, s.len());
        b.extend_from_slice(s.as_bytes());
    }
    if f.overload {
        put_tlv_header(&mut b, TLV_OVERLOAD, 1);
        b.push(1);
    }
    if let Some(p) = &f.peak_hz_f64 {
        put_tlv_header(&mut b, TLV_PEAK_HZ_F64, p.len() * 8);
        for v in p {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    debug_assert_eq!(b.len(), total);
    Ok(b)
}

fn put_tlv_header(b: &mut Vec<u8>, t: u16, len: usize) {
    b.extend_from_slice(&t.to_le_bytes());
    b.extend_from_slice(&(len as u16).to_le_bytes());
}

/// Decode one frame; TLV 2 (stats) is validated and dropped. See [`decode_ext`].
pub fn decode(b: &[u8]) -> Result<SpectrumFrame, DecodeError> {
    decode_ext(b).map(|d| d.frame)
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

/// Decode one frame including its stats TLV. Every size is checked against the input length
/// and the `sa_core::limits` caps before anything is allocated, so the largest allocation is
/// never bigger than the input.
pub fn decode_ext(b: &[u8]) -> Result<Decoded, DecodeError> {
    if b.len() < HEADER_LEN {
        return Err(DecodeError::Short);
    }
    if b.len() > MAX_WS_MESSAGE {
        return Err(DecodeError::TooLarge { n: b.len() as u64 });
    }
    if b[0..4] != MAGIC {
        return Err(DecodeError::Magic);
    }
    if b[4] != VER_MAJOR {
        return Err(DecodeError::Version { major: b[4] });
    }
    let kind = FrameKind::from_u8(b[6]).ok_or(DecodeError::Kind(b[6]))?;
    let flags = b[7];
    let n = u32_at(b, 44);
    if n > MAX_FRAME_VALUES {
        return Err(DecodeError::TooLarge { n: n as u64 });
    }
    let data_end = HEADER_LEN + 4 * n as usize; // n ≤ 2^18, cannot overflow
    if b.len() < data_end {
        return Err(DecodeError::LengthMismatch);
    }
    let has_tlvs = flags & FLAG_TLVS != 0;
    if !has_tlvs && b.len() != data_end {
        return Err(DecodeError::LengthMismatch);
    }

    let mut data = Vec::with_capacity(n as usize);
    for c in b[HEADER_LEN..data_end].chunks_exact(4) {
        data.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
    }

    let mut frame = SpectrumFrame::new(kind, data)
        .with_seq(u64_at(b, 12))
        .with_t_ns(u64_at(b, 20))
        .with_stream_id(u16_at(b, 8))
        .with_freq(f64::from_bits(u64_at(b, 28)), f64::from_bits(u64_at(b, 36)))
        .with_complex_source(flags & FLAG_COMPLEX != 0)
        .with_fftshifted(flags & FLAG_FFTSHIFTED != 0);
    let mut stats_json = None;
    let mut seen_overload = false;

    let mut o = data_end;
    while o < b.len() {
        if b.len() - o < 4 {
            return Err(DecodeError::BadTlv);
        }
        let t = u16_at(b, o);
        let len = u16_at(b, o + 2) as usize;
        o += 4;
        if b.len() - o < len {
            return Err(DecodeError::BadTlv);
        }
        let body = &b[o..o + len];
        o += len;
        match t {
            TLV_BAND_EDGES => {
                if len % 8 != 0 || frame.band_edges_hz.is_some() {
                    return Err(DecodeError::BadTlv);
                }
                let mut edges = Vec::with_capacity(len / 8);
                for c in body.chunks_exact(8) {
                    edges.push(f64::from_le_bytes(c.try_into().expect("8 bytes")));
                }
                frame.band_edges_hz = Some(edges);
            }
            TLV_STATS => {
                if len > MAX_STATS_JSON || stats_json.is_some() {
                    return Err(DecodeError::BadTlv);
                }
                let s = std::str::from_utf8(body).map_err(|_| DecodeError::BadTlv)?;
                stats_json = Some(s.to_owned());
            }
            TLV_OVERLOAD => {
                if len != 1 || seen_overload {
                    return Err(DecodeError::BadTlv);
                }
                seen_overload = true;
                frame.overload = body[0] != 0;
            }
            TLV_PEAK_HZ_F64 => {
                // Strict like the other known TLVs: Peaks only, one f64 per data pair, once.
                if kind != FrameKind::Peaks
                    || len != 8 * (n as usize / 2)
                    || frame.peak_hz_f64.is_some()
                {
                    return Err(DecodeError::BadTlv);
                }
                let mut hz = Vec::with_capacity(len / 8);
                for c in body.chunks_exact(8) {
                    hz.push(f64::from_le_bytes(c.try_into().expect("8 bytes")));
                }
                frame.peak_hz_f64 = Some(hz);
            }
            _ => {} // unknown: skip (forward compatible)
        }
    }
    Ok(Decoded { frame, stats_json })
}
