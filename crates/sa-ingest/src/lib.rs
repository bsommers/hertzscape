//! sa-ingest: sample sources for Hertzscape (see specs/001-neon-spectrum/plan.md, tests I-01..I-11).
//!
//! Every source implements [`sa_core::Source`]; [`open_source`] builds one from a URI:
//!
//! ```text
//! gen:<sine|chirp|noise|multitone|am|fm|fsk|qpsk>?f=&fs=&amp=&seed=&iq=0|1&fc=&dur=
//! file:/x.wav | file:/x.flac
//! csv:/x.csv?col=N|name[,..]&fs=
//! iq:/x.cu8?fmt=cf32|cs16|cs8|cu8&fs=&fc=
//! sigmf:/x.sigmf-meta
//! stdin:f32le|s16le|cf32?fs=&ch=
//! tcp:host:port?fmt=&fs=&fc=&ch=&timeout_ms=
//! rtl_tcp:host:port?fc=&fs=&gain=&timeout_ms=
//! audio:default|<device name>          (feature `audio`)
//! soapy:driver=rtlsdr?fc=&fs=&gain=     (feature `sdr`)
//! ```
//!
//! Hardening: every header-declared length is checked against the real file size and
//! `sa_core::limits` before allocating; block sizes are bounded by `max_samples` and
//! [`MAX_BLOCK_SAMPLES`]; malformed input yields `SourceError`, never a panic.

pub mod csv;
pub mod file;
mod flac;
pub mod generator;
pub mod net;
pub mod raw;
pub mod record;
pub mod sigmf;
pub mod uri;
pub mod wav;

#[cfg(feature = "audio")]
pub mod audio;
#[cfg(feature = "sdr")]
pub mod soapy;
#[cfg(any(test, feature = "test-util"))]
pub mod testutil;

use std::io;

pub use sa_core::{Block, Samples, Source, SourceError, SourceInfo, SourceKind};

use raw::{EofMode, RawSource, SampleFormat, Seekable, Stream};
use uri::Uri;

/// Upper bound on samples per channel in one block, regardless of `max_samples`.
pub const MAX_BLOCK_SAMPLES: usize = 1 << 20;
/// Maximum interleaved channels accepted from any header or URI.
pub const MAX_CHANNELS: u16 = 32;

/// Builds a source from a URI (grammar in the crate docs).
pub fn open_source(uri: &str) -> Result<Box<dyn Source>, SourceError> {
    let mut u = Uri::parse(uri)?;
    let src: Box<dyn Source> = match u.scheme.as_str() {
        "gen" => Box::new(generator::Generator::from_uri(&mut u)?),
        "file" => {
            let p = u.path()?;
            u.finish()?;
            Box::new(file::FileSource::open(&p)?)
        }
        "csv" => Box::new(csv::CsvSource::from_uri(&mut u)?),
        "iq" => Box::new(open_iq(&mut u)?),
        "sigmf" => {
            let p = u.path()?;
            u.finish()?;
            Box::new(sigmf::open(&p)?)
        }
        "stdin" => Box::new(open_stdin(&mut u)?),
        "tcp" => Box::new(net::open_tcp(&mut u)?),
        "rtl_tcp" => Box::new(net::RtlTcpSource::from_uri(&mut u)?),
        #[cfg(feature = "audio")]
        "audio" => Box::new(audio::AudioSource::from_uri(&mut u)?),
        #[cfg(feature = "sdr")]
        "soapy" => Box::new(soapy::SoapySource::from_uri(&mut u)?),
        #[cfg(not(feature = "audio"))]
        "audio" => {
            return Err(SourceError::Unsupported(
                "audio: built without the `audio` feature".into(),
            ));
        }
        #[cfg(not(feature = "sdr"))]
        "soapy" => {
            return Err(SourceError::Unsupported(
                "soapy: built without the `sdr` feature".into(),
            ));
        }
        other => return Err(SourceError::Unsupported(format!("source scheme {other:?}"))),
    };
    Ok(src)
}

/// Sources that can be offered without opening anything: generator presets, plus audio
/// input devices when built with `audio`.
pub fn list_sources() -> Vec<SourceInfo> {
    #[allow(unused_mut)]
    let mut v = generator::presets();
    #[cfg(feature = "audio")]
    v.extend(audio::list_devices());
    v
}

/// Opens a raw IQ file (`iq:/x.cu8?fmt=&fs=&fc=`).
pub fn open_iq(u: &mut Uri) -> Result<RawSource, SourceError> {
    let path = u.path()?;
    let fmt = match u.str("fmt") {
        Some(f) => SampleFormat::parse(&f)?,
        None => SampleFormat::from_extension(&path).ok_or_else(|| {
            SourceError::Malformed("iq: fmt= missing and not implied by the file extension".into())
        })?,
    };
    let fs = u.sample_rate("fs", None)?;
    let fc = u.f64("fc")?.unwrap_or(0.0);
    u.finish()?;
    open_raw_file(
        &path,
        fmt,
        fs,
        fc,
        0,
        None,
        SourceKind::File,
        &format!("iq:{}", path.display()),
    )
}

/// Opens `len` bytes (or the rest of the file) at `offset` of `path` as raw samples.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open_raw_file(
    path: &std::path::Path,
    fmt: SampleFormat,
    fs: f64,
    fc: f64,
    offset: u64,
    len: Option<u64>,
    kind: SourceKind,
    id: &str,
) -> Result<RawSource, SourceError> {
    let f = std::fs::File::open(path)?;
    let file_len = f.metadata()?.len();
    let avail = file_len.saturating_sub(offset);
    let len = len.map_or(avail, |l| l.min(avail));
    let frames = len / fmt.sample_bytes() as u64;
    let info = SourceInfo {
        id: id.to_string(),
        kind,
        sample_rate: fs,
        center_hz: fc,
        channels: 1,
        complex: fmt.is_complex(),
        seekable: true,
        duration_s: Some(frames as f64 / fs),
    };
    use std::io::{Read, Seek, SeekFrom};
    let mut r = io::BufReader::new(f);
    r.seek(SeekFrom::Start(offset))?;
    let r = r.take(len);
    Ok(RawSource::new(
        Box::new(Seekable(TakeSeek {
            inner: r,
            start: offset,
            len,
        })),
        fmt,
        1,
        info,
        EofMode::End,
        true,
    )
    .with_data_offset(0))
}

/// `Take` that can seek within its window (offsets relative to the window start).
struct TakeSeek<R> {
    inner: io::Take<R>,
    start: u64,
    len: u64,
}
impl<R: io::Read> io::Read for TakeSeek<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}
impl<R: io::Read + io::Seek> io::Seek for TakeSeek<R> {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        let io::SeekFrom::Start(rel) = pos else {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "relative seek"));
        };
        let rel = rel.min(self.len);
        self.inner
            .get_mut()
            .seek(io::SeekFrom::Start(self.start + rel))?;
        self.inner.set_limit(self.len - rel);
        Ok(rel)
    }
}

/// `stdin:f32le|s16le|cf32?fs=&ch=`.
pub fn open_stdin(u: &mut Uri) -> Result<RawSource, SourceError> {
    let fmt = SampleFormat::parse(if u.target.is_empty() {
        "f32le"
    } else {
        &u.target
    })?;
    let fs = u.sample_rate("fs", Some(48_000.0))?;
    let ch = channels_param(u, fmt)?;
    let fc = u.f64("fc")?.unwrap_or(0.0);
    u.finish()?;
    let info = SourceInfo {
        id: format!("stdin:{}", u.target),
        kind: SourceKind::Stdin,
        sample_rate: fs,
        center_hz: fc,
        channels: ch,
        complex: fmt.is_complex(),
        seekable: false,
        duration_s: None,
    };
    Ok(RawSource::new(
        Box::new(Stream(io::stdin())),
        fmt,
        ch,
        info,
        EofMode::End,
        false,
    ))
}

pub(crate) fn channels_param(u: &mut Uri, fmt: SampleFormat) -> Result<u16, SourceError> {
    let ch = u.u64("ch")?.unwrap_or(1);
    if fmt.is_complex() && ch != 1 {
        return Err(SourceError::Unsupported(
            "multi-channel complex streams".into(),
        ));
    }
    if ch == 0 || ch > MAX_CHANNELS as u64 {
        return Err(SourceError::Limit {
            what: "channels",
            got: ch,
            max: MAX_CHANNELS as u64,
        });
    }
    Ok(ch as u16)
}

/// Source clock for sample index `pos`.
pub(crate) fn t0_ns(pos: u64, fs: f64) -> u64 {
    (pos as f64 * 1e9 / fs) as u64
}

/// Maps socket timeouts to `Timeout` and resets/EOF to `Disconnected`.
pub(crate) fn map_io(e: io::Error) -> SourceError {
    use io::ErrorKind::*;
    match e.kind() {
        WouldBlock | TimedOut => SourceError::Timeout,
        ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof | NotConnected => {
            SourceError::Disconnected
        }
        _ => SourceError::Io(e),
    }
}
