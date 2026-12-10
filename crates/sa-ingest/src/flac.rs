//! Defensive FLAC metadata handling, applied before symphonia ever sees the file.
//!
//! symphonia sizes buffers from lengths stored inside comment and picture blocks (including
//! pictures base64-encoded in a comment), so a 1 KiB file can request gigabytes (I-03). Nothing
//! here uses that metadata, so those blocks are presented as padding, which is skipped without
//! being read into memory. The file keeps its length and offsets, so seeking is unaffected.

use std::io::{self, Read, Seek, SeekFrom};

use sa_core::SourceError;
use symphonia::core::io::MediaSource;

/// Upper bound on the number of metadata blocks.
const MAX_BLOCKS: usize = 1024;

const PADDING: u8 = 1;
const APPLICATION: u8 = 2;
const VORBIS_COMMENT: u8 = 4;
const CUESHEET: u8 = 5;
const PICTURE: u8 = 6;

fn malformed(msg: impl Into<String>) -> SourceError {
    SourceError::Malformed(format!("flac: {}", msg.into()))
}

/// Walks the metadata blocks of a `file_len`-byte FLAC and returns, in file order, the header
/// bytes to rewrite as `(offset, padding_header)`.
fn scan<R: Read + Seek + ?Sized>(r: &mut R, file_len: u64) -> Result<Vec<(u64, u8)>, SourceError> {
    let mut patches = Vec::new();
    let mut pos: u64 = 4; // after the "fLaC" marker
    for _ in 0..MAX_BLOCKS {
        r.seek(SeekFrom::Start(pos))?;
        let mut h = [0u8; 4];
        r.read_exact(&mut h).map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => malformed("truncated metadata block header"),
            _ => SourceError::Io(e),
        })?;
        let kind = h[0] & 0x7f;
        let len = u64::from(u32::from_be_bytes([0, h[1], h[2], h[3]]));
        let remaining = file_len.saturating_sub(pos + 4);
        if len > remaining {
            return Err(malformed(format!(
                "metadata block {kind} claims {len} bytes but only {remaining} remain"
            )));
        }
        if matches!(kind, APPLICATION | VORBIS_COMMENT | CUESHEET | PICTURE) {
            patches.push((pos, (h[0] & 0x80) | PADDING));
        }
        if h[0] & 0x80 != 0 {
            return Ok(patches);
        }
        pos += 4 + len;
    }
    Err(malformed("too many metadata blocks"))
}

/// A FLAC stream with its unused metadata blocks relabelled as padding.
pub(crate) struct Sanitized {
    inner: Box<dyn MediaSource>,
    patches: Vec<(u64, u8)>,
    pos: u64,
    len: u64,
}

impl Sanitized {
    pub(crate) fn new(mut inner: Box<dyn MediaSource>, len: u64) -> Result<Self, SourceError> {
        let patches = scan(&mut *inner, len)?;
        inner.seek(SeekFrom::Start(0))?;
        Ok(Self {
            inner,
            patches,
            pos: 0,
            len,
        })
    }
}

impl Read for Sanitized {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        let end = self.pos + n as u64;
        let first = self.patches.partition_point(|&(at, _)| at < self.pos);
        for &(at, byte) in self.patches[first..]
            .iter()
            .take_while(|&&(at, _)| at < end)
        {
            buf[(at - self.pos) as usize] = byte;
        }
        self.pos = end;
        Ok(n)
    }
}

impl Seek for Sanitized {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = self.inner.seek(to)?;
        Ok(self.pos)
    }
}

impl MediaSource for Sanitized {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}
