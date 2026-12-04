//! Defensive WAV (RIFF/WAVE) header validation, run before symphonia ever sees the file.
//!
//! Every chunk length is checked against the bytes actually remaining, so a header claiming
//! a 4 GiB data chunk in a 1 KiB file is `Malformed` before any allocation (I-03).

use std::io::{Read, Seek, SeekFrom};

use sa_core::{SourceError, limits};

use crate::MAX_CHANNELS;

/// Upper bound on the number of chunks walked before `data`.
const MAX_CHUNKS: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WavHeader {
    /// 1 = PCM int, 3 = IEEE float (extensible resolved to its sub-format).
    pub format_tag: u16,
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub block_align: u16,
    pub data_offset: u64,
    pub data_len: u64,
}

impl WavHeader {
    pub fn frames(&self) -> u64 {
        self.data_len / self.block_align.max(1) as u64
    }
}

fn malformed(msg: impl Into<String>) -> SourceError {
    SourceError::Malformed(format!("wav: {}", msg.into()))
}

fn read_exact<R: Read>(r: &mut R, buf: &mut [u8], what: &str) -> Result<(), SourceError> {
    r.read_exact(buf).map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => malformed(format!("truncated {what}")),
        _ => SourceError::Io(e),
    })
}

fn u16le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn u32le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// Validates the RIFF structure of a `file_len`-byte WAV and returns its format.
pub fn validate<R: Read + Seek>(r: &mut R, file_len: u64) -> Result<WavHeader, SourceError> {
    r.seek(SeekFrom::Start(0))?;
    let mut hdr = [0u8; 12];
    read_exact(r, &mut hdr, "RIFF header")?;
    if &hdr[0..4] != b"RIFF" || &hdr[8..12] != b"WAVE" {
        return Err(malformed("not a RIFF/WAVE file"));
    }
    let mut pos: u64 = 12;
    let mut fmt: Option<(u16, u16, u32, u16, u16)> = None;
    for _ in 0..MAX_CHUNKS {
        let mut ch = [0u8; 8];
        read_exact(r, &mut ch, "chunk header")?;
        pos += 8;
        let id = [ch[0], ch[1], ch[2], ch[3]];
        let size = u32le(&ch[4..8]) as u64;
        let remaining = file_len.saturating_sub(pos);
        if size > remaining {
            return Err(malformed(format!(
                "chunk {:?} claims {size} bytes but only {remaining} remain",
                String::from_utf8_lossy(&id)
            )));
        }
        match &id {
            b"fmt " => {
                if !(16..=64).contains(&size) {
                    return Err(malformed(format!("fmt chunk size {size} not in 16..=64")));
                }
                let mut b = [0u8; 64];
                read_exact(r, &mut b[..size as usize], "fmt chunk")?;
                let mut tag = u16le(&b[0..2]);
                let channels = u16le(&b[2..4]);
                let rate = u32le(&b[4..8]);
                let align = u16le(&b[12..14]);
                let bits = u16le(&b[14..16]);
                if tag == 0xFFFE {
                    if size < 40 {
                        return Err(malformed("WAVE_FORMAT_EXTENSIBLE fmt chunk too short"));
                    }
                    tag = u16le(&b[24..26]);
                }
                fmt = Some((tag, channels, rate, align, bits));
                pos += size;
                if size % 2 == 1 && pos < file_len {
                    r.seek(SeekFrom::Current(1))?;
                    pos += 1;
                }
            }
            b"data" => {
                let (tag, channels, rate, align, bits) =
                    fmt.ok_or_else(|| malformed("data chunk before fmt chunk"))?;
                check_format(tag, channels, rate, align, bits)?;
                return Ok(WavHeader {
                    format_tag: tag,
                    channels,
                    sample_rate: rate,
                    bits_per_sample: bits,
                    block_align: align,
                    data_offset: pos,
                    data_len: size,
                });
            }
            _ => {
                let skip = size + (size & 1);
                pos = pos.saturating_add(skip);
                if pos > file_len {
                    return Err(malformed("chunk padding runs past end of file"));
                }
                r.seek(SeekFrom::Start(pos))?;
            }
        }
    }
    Err(malformed(format!(
        "no data chunk within {MAX_CHUNKS} chunks"
    )))
}

fn check_format(
    tag: u16,
    channels: u16,
    rate: u32,
    align: u16,
    bits: u16,
) -> Result<(), SourceError> {
    match (tag, bits) {
        (1, 8 | 16 | 24 | 32) | (3, 32 | 64) => {}
        _ => {
            return Err(malformed(format!(
                "unsupported format tag {tag} with {bits} bits per sample"
            )));
        }
    }
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(malformed(format!(
            "channel count {channels} not in 1..={MAX_CHANNELS}"
        )));
    }
    if rate == 0 || rate as f64 > limits::MAX_SAMPLE_RATE {
        return Err(malformed(format!("sample rate {rate}")));
    }
    let expect = channels as u32 * bits.div_ceil(8) as u32;
    if align as u32 != expect {
        return Err(malformed(format!("block_align {align} != {expect}")));
    }
    Ok(())
}
