//! Audio files (WAV, FLAC) decoded by symphonia to interleaved f32 in [-1, 1].

use std::fs::File;
use std::io::{Cursor, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use sa_core::{Block, Samples, Source, SourceError, SourceInfo, SourceKind};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::{MAX_BLOCK_SAMPLES, MAX_CHANNELS, flac, t0_ns, wav};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Container {
    Wav,
    Flac,
}

pub struct FileSource {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    channels: u16,
    info: SourceInfo,
    /// Decoded, not yet delivered interleaved samples.
    pending: Vec<f32>,
    pending_off: usize,
    /// Frames to discard after an accurate seek landed early.
    skip_frames: u64,
    seq: u64,
    pos: u64,
    eof: bool,
}

fn sym_err(e: SymError) -> SourceError {
    match e {
        SymError::IoError(e) => SourceError::Io(e),
        SymError::DecodeError(m) => SourceError::Malformed(format!("decode: {m}")),
        SymError::Unsupported(m) => SourceError::Unsupported(m.to_string()),
        SymError::LimitError(m) => SourceError::Malformed(format!("limit: {m}")),
        SymError::SeekError(k) => SourceError::Malformed(format!("seek: {k:?}")),
        SymError::ResetRequired => SourceError::Unsupported("stream reset".into()),
    }
}

/// Runs a symphonia call, turning any panic inside the decoder into `Malformed`.
fn guarded<T>(f: impl FnOnce() -> Result<T, SourceError>) -> Result<T, SourceError> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(SourceError::Malformed(
            "decoder panicked on malformed input".into(),
        ))
    })
}

fn sniff(head: &[u8]) -> Option<Container> {
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE" {
        Some(Container::Wav)
    } else if head.len() >= 4 && &head[0..4] == b"fLaC" {
        Some(Container::Flac)
    } else {
        None
    }
}

impl FileSource {
    /// Opens a WAV or FLAC file (`file:/x.wav`).
    pub fn open(path: &Path) -> Result<Self, SourceError> {
        let mut f = File::open(path)?;
        let len = f.metadata()?.len();
        let mut head = [0u8; 12];
        let n = read_up_to(&mut f, &mut head)?;
        let kind = sniff(&head[..n]).ok_or_else(|| {
            SourceError::Unsupported(format!("{}: not a WAV or FLAC file", path.display()))
        })?;
        if kind == Container::Wav {
            wav::validate(&mut f, len)?;
        }
        Self::from_media(Box::new(f), len, kind, format!("file:{}", path.display()))
    }

    /// Decodes an in-memory WAV/FLAC image (used by fuzz/property tests and uploads).
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, SourceError> {
        let kind = sniff(&bytes)
            .ok_or_else(|| SourceError::Unsupported("not a WAV or FLAC image".into()))?;
        let len = bytes.len() as u64;
        let mut c = Cursor::new(bytes);
        if kind == Container::Wav {
            wav::validate(&mut c, len)?;
        }
        Self::from_media(Box::new(c), len, kind, "file:<memory>".into())
    }

    fn from_media(
        src: Box<dyn MediaSource>,
        len: u64,
        kind: Container,
        id: String,
    ) -> Result<Self, SourceError> {
        guarded(move || {
            let mut src: Box<dyn MediaSource> = match kind {
                Container::Wav => src,
                Container::Flac => Box::new(flac::Sanitized::new(src, len)?),
            };
            src.seek(std::io::SeekFrom::Start(0))?;
            let mss = MediaSourceStream::new(src, Default::default());
            let mut hint = Hint::new();
            hint.with_extension(match kind {
                Container::Wav => "wav",
                Container::Flac => "flac",
            });
            let probed = symphonia::default::get_probe()
                .format(
                    &hint,
                    mss,
                    &FormatOptions::default(),
                    &MetadataOptions::default(),
                )
                .map_err(sym_err)?;
            let format = probed.format;
            let track = format
                .tracks()
                .iter()
                .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
                .ok_or_else(|| SourceError::Malformed("no audio track".into()))?;
            let params = track.codec_params.clone();
            let track_id = track.id;
            let fs = params
                .sample_rate
                .ok_or_else(|| SourceError::Malformed("missing sample rate".into()))?;
            let fs = crate::uri::check_rate(fs as f64)?;
            let channels = params
                .channels
                .map(|c| c.count())
                .ok_or_else(|| SourceError::Malformed("missing channel layout".into()))?;
            if channels == 0 || channels > MAX_CHANNELS as usize {
                return Err(SourceError::Limit {
                    what: "channels",
                    got: channels as u64,
                    max: MAX_CHANNELS as u64,
                });
            }
            let decoder = symphonia::default::get_codecs()
                .make(&params, &DecoderOptions::default())
                .map_err(sym_err)?;
            let info = SourceInfo {
                id,
                kind: SourceKind::File,
                sample_rate: fs,
                center_hz: 0.0,
                channels: channels as u16,
                complex: false,
                seekable: true,
                duration_s: params.n_frames.map(|n| n as f64 / fs),
            };
            Ok(Self {
                format,
                decoder,
                track_id,
                channels: channels as u16,
                info,
                pending: Vec::new(),
                pending_off: 0,
                skip_frames: 0,
                seq: 0,
                pos: 0,
                eof: false,
            })
        })
    }

    /// Decodes the next packet into `pending`. Returns false at end of stream.
    fn decode_next(&mut self) -> Result<bool, SourceError> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                Err(SymError::ResetRequired) => return Ok(false),
                Err(e) => return Err(sym_err(e)),
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            let decoded = self.decoder.decode(&packet).map_err(sym_err)?;
            let spec = *decoded.spec();
            if spec.channels.count() != self.channels as usize {
                return Err(SourceError::Malformed(
                    "channel count changed mid-stream".into(),
                ));
            }
            if decoded.frames() == 0 {
                continue;
            }
            let mut sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
            sb.copy_interleaved_ref(decoded);
            let ch = self.channels as usize;
            let mut s = sb.samples();
            if self.skip_frames > 0 {
                let skip = (self.skip_frames as usize).min(s.len() / ch);
                self.skip_frames -= skip as u64;
                s = &s[skip * ch..];
            }
            self.pending.drain(..self.pending_off);
            self.pending_off = 0;
            self.pending.extend(s.iter().map(|v| {
                if v.is_finite() {
                    v.clamp(-1.0, 1.0)
                } else {
                    *v
                }
            }));
            return Ok(true);
        }
    }
}

fn read_up_to(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

impl Source for FileSource {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    fn read(&mut self, max_samples: usize) -> Result<Option<Block>, SourceError> {
        let ch = self.channels as usize;
        let want = max_samples.clamp(1, MAX_BLOCK_SAMPLES) * ch;
        while !self.eof && self.pending.len() - self.pending_off < want {
            if !guarded(|| self.decode_next())? {
                self.eof = true;
            }
        }
        let avail = (self.pending.len() - self.pending_off) / ch * ch;
        let take = avail.min(want);
        if take == 0 {
            return Ok(None);
        }
        let data = self.pending[self.pending_off..self.pending_off + take].to_vec();
        self.pending_off += take;
        let frames = (take / ch) as u64;
        let block = Block {
            seq: self.seq,
            t0_ns: t0_ns(self.pos, self.info.sample_rate),
            sample_rate: self.info.sample_rate,
            center_hz: 0.0,
            samples: Samples::Real {
                channels: self.channels,
                data,
            },
        };
        self.seq += 1;
        self.pos += frames;
        Ok(Some(block))
    }

    fn seek(&mut self, t_s: f64) -> Result<(), SourceError> {
        if !t_s.is_finite() || t_s < 0.0 {
            return Err(SourceError::Malformed(format!("seek time {t_s}")));
        }
        let t_s = match self.info.duration_s {
            Some(d) => t_s.min(d),
            None => t_s,
        };
        let track_id = self.track_id;
        let seeked = guarded(|| {
            self.format
                .seek(
                    SeekMode::Accurate,
                    SeekTo::Time {
                        time: Time::new(t_s.trunc() as u64, t_s.fract()),
                        track_id: Some(track_id),
                    },
                )
                .map_err(sym_err)
        })?;
        self.decoder.reset();
        self.pending.clear();
        self.pending_off = 0;
        self.eof = false;
        // WAV and FLAC use a 1/fs time base, so timestamps are sample indices.
        self.skip_frames = seeked.required_ts.saturating_sub(seeked.actual_ts);
        self.pos = seeked.required_ts;
        Ok(())
    }
}
