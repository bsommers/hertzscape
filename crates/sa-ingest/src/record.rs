//! Raw-sample writers shared by `hertzscape record` and the server's `POST /api/record`.
//!
//! * `.cf32`: interleaved little-endian f32 I/Q (`iq:` reads it back). Real mono sources are
//!   written with Q = 0; multi-channel real sources must use `.wav`.
//! * `.wav`: 32-bit IEEE float, one channel per source channel (I/Q as two channels for complex
//!   sources); the header's sizes are patched on [`SampleWriter::finish`] (or on drop).

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use sa_core::{Samples, SourceInfo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordFormat {
    Cf32,
    Wav,
}

impl RecordFormat {
    pub fn extension(self) -> &'static str {
        match self {
            RecordFormat::Cf32 => "cf32",
            RecordFormat::Wav => "wav",
        }
    }

    /// From a path's extension (case-insensitive): `.cf32` or `.wav`.
    pub fn from_path(p: &Path) -> Option<Self> {
        match p.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "cf32" => Some(RecordFormat::Cf32),
            "wav" => Some(RecordFormat::Wav),
            _ => None,
        }
    }
}

const WAV_HEADER: usize = 44;
/// Largest WAV data chunk (the RIFF size field is u32).
pub const WAV_MAX_DATA: u64 = u32::MAX as u64 - 36;

fn wav_header(channels: u16, rate: u32, data_bytes: u32) -> [u8; WAV_HEADER] {
    let mut h = [0u8; WAV_HEADER];
    let block_align = channels as u32 * 4;
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36u32.saturating_add(data_bytes)).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&3u16.to_le_bytes()); // IEEE float
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&rate.saturating_mul(block_align).to_le_bytes());
    h[32..34].copy_from_slice(&(block_align as u16).to_le_bytes());
    h[34..36].copy_from_slice(&32u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

fn invalid(m: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, m.into())
}

/// Checks that `info` can be recorded as `fmt`; returns the bytes written per sample frame.
pub fn check_format(fmt: RecordFormat, info: &SourceInfo) -> io::Result<u64> {
    let fs = info.sample_rate;
    match fmt {
        RecordFormat::Cf32 => {
            if !info.complex && info.channels > 1 {
                return Err(invalid(
                    "multi-channel real sources must be recorded to .wav",
                ));
            }
            Ok(8)
        }
        RecordFormat::Wav => {
            if !(fs.is_finite() && fs >= 1.0 && fs.fract() == 0.0 && fs <= u32::MAX as f64) {
                return Err(invalid(format!(
                    "WAV needs an integer sample rate, got {fs}"
                )));
            }
            Ok(wav_channels(info) as u64 * 4)
        }
    }
}

fn wav_channels(info: &SourceInfo) -> u16 {
    if info.complex {
        2
    } else {
        info.channels.max(1)
    }
}

/// Streams raw samples to a `.cf32` or `.wav` file.
pub struct SampleWriter {
    w: Option<BufWriter<File>>,
    fmt: RecordFormat,
    channels: u16,
    rate: u32,
    bytes_per_frame: u64,
    frames: u64,
}

impl SampleWriter {
    /// Wraps an already-created file (the caller decides how it is opened, e.g. `create_new`).
    pub fn new(file: File, fmt: RecordFormat, info: &SourceInfo) -> io::Result<Self> {
        let bytes_per_frame = check_format(fmt, info)?;
        let channels = wav_channels(info);
        let rate = if fmt == RecordFormat::Wav {
            info.sample_rate as u32
        } else {
            0
        };
        let mut w = BufWriter::new(file);
        if fmt == RecordFormat::Wav {
            w.write_all(&wav_header(channels, rate, 0))?;
        }
        Ok(Self {
            w: Some(w),
            fmt,
            channels,
            rate,
            bytes_per_frame,
            frames: 0,
        })
    }

    /// Creates (truncates) `path`; the format comes from its extension.
    pub fn create(path: &Path, info: &SourceInfo) -> io::Result<Self> {
        let fmt = RecordFormat::from_path(path).ok_or_else(|| {
            invalid(format!(
                "{}: extension must be .cf32 or .wav",
                path.display()
            ))
        })?;
        check_format(fmt, info)?;
        Self::new(File::create(path)?, fmt, info)
    }

    pub fn format(&self) -> RecordFormat {
        self.fmt
    }

    /// Sample frames written so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn bytes_per_frame(&self) -> u64 {
        self.bytes_per_frame
    }

    /// Payload bytes written so far (excluding the WAV header).
    pub fn data_bytes(&self) -> u64 {
        self.frames * self.bytes_per_frame
    }

    /// Writes at most `max_frames` sample frames of `s`; returns how many were written.
    pub fn write(&mut self, s: &Samples, max_frames: u64) -> io::Result<usize> {
        let mut max_frames = max_frames;
        if self.fmt == RecordFormat::Wav {
            let room = (WAV_MAX_DATA - self.data_bytes()) / self.bytes_per_frame;
            max_frames = max_frames.min(room);
        }
        let n = (s.frames() as u64).min(max_frames) as usize;
        let w = self
            .w
            .as_mut()
            .ok_or_else(|| io::Error::other("writer finished"))?;
        let mut buf = Vec::with_capacity(n * self.bytes_per_frame as usize);
        match s {
            Samples::Complex(v) => {
                for z in &v[..n] {
                    buf.extend_from_slice(&z.re.to_le_bytes());
                    buf.extend_from_slice(&z.im.to_le_bytes());
                }
            }
            Samples::Real { channels, data } => {
                let ch = (*channels).max(1) as usize;
                if self.fmt == RecordFormat::Wav && ch != self.channels as usize {
                    return Err(invalid(format!(
                        "block has {ch} channels, recording has {}",
                        self.channels
                    )));
                }
                for x in &data[..n * ch] {
                    buf.extend_from_slice(&x.to_le_bytes());
                    if self.fmt == RecordFormat::Cf32 {
                        buf.extend_from_slice(&0f32.to_le_bytes());
                    }
                }
            }
        }
        w.write_all(&buf)?;
        self.frames += n as u64;
        Ok(n)
    }

    /// Flushes and (for WAV) patches the header sizes. Returns the frames written.
    pub fn finish(mut self) -> io::Result<u64> {
        self.finish_inner()?;
        Ok(self.frames)
    }

    fn finish_inner(&mut self) -> io::Result<()> {
        let Some(mut w) = self.w.take() else {
            return Ok(());
        };
        if self.fmt == RecordFormat::Wav {
            let data = self.data_bytes().min(WAV_MAX_DATA) as u32;
            w.seek(SeekFrom::Start(0))?;
            w.write_all(&wav_header(self.channels, self.rate, data))?;
        }
        w.flush()
    }
}

impl Drop for SampleWriter {
    /// Best effort: a writer dropped without `finish` (thread exit, shutdown) still leaves a
    /// valid file.
    fn drop(&mut self) {
        let _ = self.finish_inner();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_core::SourceKind;

    fn info(complex: bool, channels: u16, fs: f64) -> SourceInfo {
        SourceInfo {
            id: "t".into(),
            kind: SourceKind::Generator,
            sample_rate: fs,
            center_hz: 0.0,
            channels,
            complex,
            seekable: false,
            duration_s: None,
        }
    }

    // cap:record
    #[test]
    fn record_wav_roundtrips_through_file_source() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.wav");
        let mut w = SampleWriter::create(&p, &info(false, 2, 8000.0)).unwrap();
        let s = Samples::Real {
            channels: 2,
            data: (0..200).map(|i| i as f32 / 400.0).collect(),
        };
        assert_eq!(w.write(&s, 60).unwrap(), 60);
        assert_eq!(w.write(&s, u64::MAX).unwrap(), 100);
        assert_eq!(w.finish().unwrap(), 160);
        let b = std::fs::read(&p).unwrap();
        assert_eq!(b.len(), 44 + 160 * 8);
        let mut src = crate::open_source(&format!("file:{}", p.display())).unwrap();
        assert_eq!(src.info().channels, 2);
        assert_eq!(src.info().sample_rate, 8000.0);
        let blk = src.read(1000).unwrap().unwrap();
        assert_eq!(blk.samples.frames(), 160);
    }

    #[test]
    fn record_cf32_and_drop_finalizes() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.cf32");
        {
            let mut w = SampleWriter::create(&p, &info(true, 1, 1e6)).unwrap();
            let v = vec![num_c(1.0, -1.0); 10];
            w.write(&Samples::Complex(v), 4).unwrap();
        }
        let b = std::fs::read(&p).unwrap();
        assert_eq!(b.len(), 32);
        assert_eq!(f32::from_le_bytes(b[4..8].try_into().unwrap()), -1.0);
        // WAV dropped mid-way still has a patched header.
        let p = d.path().join("b.wav");
        {
            let mut w = SampleWriter::create(&p, &info(false, 1, 48000.0)).unwrap();
            let s = Samples::Real {
                channels: 1,
                data: vec![0.5; 10],
            };
            w.write(&s, 10).unwrap();
        }
        let b = std::fs::read(&p).unwrap();
        assert_eq!(u32::from_le_bytes(b[40..44].try_into().unwrap()), 40);
    }

    #[test]
    fn record_rejects_bad_formats() {
        let d = tempfile::tempdir().unwrap();
        assert!(SampleWriter::create(&d.path().join("x.mp3"), &info(false, 1, 48000.0)).is_err());
        assert!(SampleWriter::create(&d.path().join("x.cf32"), &info(false, 2, 48000.0)).is_err());
        assert!(SampleWriter::create(&d.path().join("x.wav"), &info(false, 1, 44100.5)).is_err());
        assert!(!d.path().join("x.mp3").exists());
    }

    fn num_c(re: f32, im: f32) -> sa_core::Complex32 {
        sa_core::Complex32::new(re, im)
    }
}
