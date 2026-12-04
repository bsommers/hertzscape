//! Raw interleaved sample streams: `iq:` files, `stdin:`, `tcp:` and SigMF data files.

use std::io::{self, Read, Seek, SeekFrom};

use sa_core::{Block, Complex32, Samples, Source, SourceError, SourceInfo};

use crate::{MAX_BLOCK_SAMPLES, map_io, t0_ns};

/// On-the-wire sample encodings (all little-endian).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    /// Complex f32 (I, Q).
    Cf32,
    /// Complex i16, scaled by 1/32768.
    Cs16,
    /// Complex i8, scaled by 1/128.
    Cs8,
    /// Complex u8 (rtl-sdr), centered: (x - 127.5) / 127.5.
    Cu8,
    /// Real f32.
    F32,
    /// Real i16, scaled by 1/32768.
    S16,
}

impl SampleFormat {
    pub fn parse(s: &str) -> Result<Self, SourceError> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "cf32" | "cf32le" | "cf32_le" | "cfile" | "fc32" => Self::Cf32,
            "cs16" | "cs16le" | "ci16_le" | "sc16" => Self::Cs16,
            "cs8" | "ci8" | "sc8" => Self::Cs8,
            "cu8" | "uc8" => Self::Cu8,
            "f32le" | "f32" | "rf32_le" => Self::F32,
            "s16le" | "s16" | "ri16_le" => Self::S16,
            other => return Err(SourceError::Unsupported(format!("sample format {other:?}"))),
        })
    }

    pub fn is_complex(self) -> bool {
        !matches!(self, Self::F32 | Self::S16)
    }

    /// Bytes per scalar component.
    fn component_bytes(self) -> usize {
        match self {
            Self::Cf32 | Self::F32 => 4,
            Self::Cs16 | Self::S16 => 2,
            Self::Cs8 | Self::Cu8 => 1,
        }
    }

    /// Bytes per sample per channel (complex samples are two components).
    pub fn sample_bytes(self) -> usize {
        self.component_bytes() * if self.is_complex() { 2 } else { 1 }
    }

    /// Decodes one scalar component at the start of `b`.
    #[inline]
    fn component(self, b: &[u8]) -> f32 {
        match self {
            Self::Cf32 | Self::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            Self::Cs16 | Self::S16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
            Self::Cs8 => b[0] as i8 as f32 / 128.0,
            Self::Cu8 => (b[0] as f32 - 127.5) / 127.5,
        }
    }

    /// Decodes whole frames from `bytes` (length must be a multiple of the frame size).
    pub fn decode(self, bytes: &[u8], channels: u16) -> Samples {
        let cb = self.component_bytes();
        if self.is_complex() {
            Samples::Complex(
                bytes
                    .chunks_exact(cb * 2)
                    .map(|c| Complex32::new(self.component(c), self.component(&c[cb..])))
                    .collect(),
            )
        } else {
            Samples::Real {
                channels,
                data: bytes.chunks_exact(cb).map(|c| self.component(c)).collect(),
            }
        }
    }

    /// Format implied by a file extension (`.cu8`, `.cs16`, `.cfile`, ...).
    pub fn from_extension(path: &std::path::Path) -> Option<Self> {
        Self::parse(path.extension()?.to_str()?).ok()
    }
}

/// Byte stream that can optionally seek.
pub trait RawIo: Read + Send {
    fn seek_to(&mut self, _byte: u64) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "not seekable"))
    }
}

/// Seekable wrapper for files and in-memory cursors.
pub struct Seekable<R>(pub R);
impl<R: Read> Read for Seekable<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}
impl<R: Read + Seek + Send> RawIo for Seekable<R> {
    fn seek_to(&mut self, byte: u64) -> io::Result<()> {
        self.0.seek(SeekFrom::Start(byte)).map(|_| ())
    }
}

/// Non-seekable stream wrapper (stdin, sockets).
pub struct Stream<R>(pub R);
impl<R: Read> Read for Stream<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}
impl<R: Read + Send> RawIo for Stream<R> {}

/// How end-of-input is reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EofMode {
    /// Files and pipes: EOF is a clean end (`Ok(None)`).
    End,
    /// Network peers: EOF means the peer went away (`SourceError::Disconnected`).
    Disconnect,
}

/// Interleaved raw samples from any byte stream.
pub struct RawSource {
    io: Box<dyn RawIo>,
    fmt: SampleFormat,
    channels: u16,
    info: SourceInfo,
    seq: u64,
    pos: u64,
    /// Bytes carried over from the previous read (an incomplete frame).
    carry: Vec<u8>,
    /// Number of partial trailing frames dropped at EOF.
    partial_dropped: u64,
    /// Bytes discarded with those partial frames.
    partial_bytes: u64,
    eof: bool,
    eof_mode: EofMode,
    /// Fill the whole block before returning (files) vs. return what is available (streams).
    fill: bool,
    /// Byte offset of sample 0 in the underlying stream (for seek).
    data_offset: u64,
}

impl RawSource {
    pub fn new(
        io: Box<dyn RawIo>,
        fmt: SampleFormat,
        channels: u16,
        info: SourceInfo,
        eof_mode: EofMode,
        fill: bool,
    ) -> Self {
        Self {
            io,
            fmt,
            channels: channels.max(1),
            info,
            seq: 0,
            pos: 0,
            carry: Vec::new(),
            partial_dropped: 0,
            partial_bytes: 0,
            eof: false,
            eof_mode,
            fill,
            data_offset: 0,
        }
    }

    pub fn with_data_offset(mut self, off: u64) -> Self {
        self.data_offset = off;
        self
    }

    /// Partial trailing frames dropped at EOF (I-07).
    pub fn partial_dropped(&self) -> u64 {
        self.partial_dropped
    }

    /// Bytes discarded with partial trailing frames.
    pub fn partial_bytes_dropped(&self) -> u64 {
        self.partial_bytes
    }

    pub fn format(&self) -> SampleFormat {
        self.fmt
    }

    fn frame_bytes(&self) -> usize {
        self.fmt.sample_bytes()
            * if self.fmt.is_complex() {
                1
            } else {
                self.channels as usize
            }
    }

    fn drop_carry(&mut self) {
        if !self.carry.is_empty() {
            self.partial_dropped += 1;
            self.partial_bytes += self.carry.len() as u64;
            self.carry.clear();
        }
    }

    fn end(&mut self) -> Result<Option<Block>, SourceError> {
        self.drop_carry();
        self.eof = true;
        match self.eof_mode {
            EofMode::End => Ok(None),
            EofMode::Disconnect => Err(SourceError::Disconnected),
        }
    }
}

impl Source for RawSource {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    fn read(&mut self, max_samples: usize) -> Result<Option<Block>, SourceError> {
        if self.eof {
            return match self.eof_mode {
                EofMode::End => Ok(None),
                EofMode::Disconnect => Err(SourceError::Disconnected),
            };
        }
        let frame = self.frame_bytes();
        let want = max_samples.clamp(1, MAX_BLOCK_SAMPLES) * frame;
        let mut buf = std::mem::take(&mut self.carry);
        let mut filled = buf.len();
        buf.resize(want.max(filled), 0);
        let mut hit_eof = false;
        while filled < want {
            match self.io.read(&mut buf[filled..want]) {
                Ok(0) => {
                    hit_eof = true;
                    break;
                }
                Ok(n) => {
                    filled += n;
                    if !self.fill && filled >= frame {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    buf.truncate(filled);
                    self.carry = buf;
                    return Err(map_io(e));
                }
            }
        }
        let whole = filled / frame * frame;
        self.carry = buf[whole..filled].to_vec();
        buf.truncate(whole);
        if hit_eof {
            if whole == 0 {
                return self.end();
            }
            // Deliver the last whole frames now; the next call reports EOF and drops the tail.
            self.drop_carry();
            // The next read reports end-of-stream (or the disconnect).
            self.eof = true;
        }
        let samples = self.fmt.decode(&buf, self.channels);
        let n = samples.frames() as u64;
        let block = Block {
            seq: self.seq,
            t0_ns: t0_ns(self.pos, self.info.sample_rate),
            sample_rate: self.info.sample_rate,
            center_hz: self.info.center_hz,
            samples,
        };
        self.seq += 1;
        self.pos += n;
        Ok(Some(block))
    }

    fn seek(&mut self, t_s: f64) -> Result<(), SourceError> {
        if !self.info.seekable {
            return Err(SourceError::Unsupported("seek".into()));
        }
        if !t_s.is_finite() || t_s < 0.0 {
            return Err(SourceError::Malformed(format!("seek time {t_s}")));
        }
        let mut sample = (t_s * self.info.sample_rate).round() as u64;
        if let Some(d) = self.info.duration_s {
            sample = sample.min((d * self.info.sample_rate).round() as u64);
        }
        let byte = sample
            .checked_mul(self.frame_bytes() as u64)
            .and_then(|b| b.checked_add(self.data_offset))
            .ok_or_else(|| SourceError::Malformed("seek offset overflow".into()))?;
        self.io.seek_to(byte)?;
        self.carry.clear();
        self.eof = false;
        self.pos = sample;
        Ok(())
    }
}
