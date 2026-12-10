//! I-03: a FLAC metadata block must not make the decoder allocate more than the file justifies.
//!
//! symphonia sizes buffers from lengths stored inside comment and picture blocks, so a file of
//! about 1 KiB could request gigabytes. This test binary has its own allocator to measure it.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::Path;

use sa_core::{Source, SourceError};
use sa_ingest::file::FileSource;

thread_local! {
    static LARGEST: Cell<usize> = const { Cell::new(0) };
}

struct Measure;

fn note(size: usize) {
    let _ = LARGEST.try_with(|l| l.set(l.get().max(size)));
}

unsafe impl GlobalAlloc for Measure {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        note(l.size());
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new_size: usize) -> *mut u8 {
        note(new_size);
        unsafe { System.realloc(p, l, new_size) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Measure = Measure;

/// Far above what decoding the small fixtures needs, far below the hostile lengths used here.
const CAP: usize = 8 << 20;
const HUGE: u32 = 512 << 20;

const APPLICATION: u8 = 2;
const VORBIS_COMMENT: u8 = 4;
const CUESHEET: u8 = 5;
const PICTURE: u8 = 6;

fn fixture() -> Vec<u8> {
    let p =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ingest/tone1k_s16_mono.flac");
    std::fs::read(p).unwrap()
}

/// The fixture with one extra metadata block right after STREAMINFO (bytes 4..42).
fn with_block(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut img = fixture();
    let last = img[4] & 0x80;
    img[4] &= 0x7f;
    let mut block = vec![last | kind];
    block.extend(&(body.len() as u32).to_be_bytes()[1..]);
    block.extend(body);
    img.splice(42..42, block);
    img
}

/// Opens `img` and decodes it to the end; returns the frame count and the largest allocation.
fn decode(img: Vec<u8>) -> (Result<usize, SourceError>, usize) {
    LARGEST.with(|l| l.set(0));
    let r = FileSource::from_bytes(img).and_then(|mut s| {
        let mut frames = 0;
        while let Some(b) = s.read(4096)? {
            frames += b.samples.frames();
        }
        Ok(frames)
    });
    (r, LARGEST.with(Cell::get))
}

/// The hostile block is skipped: same audio as the untouched fixture, bounded memory.
fn assert_ignored(img: Vec<u8>) {
    let want = decode(fixture()).0.unwrap();
    assert!(want > 0);
    let (got, largest) = decode(img);
    assert!(largest <= CAP, "allocated {largest} bytes in one request");
    assert_eq!(got.unwrap(), want);
}

fn comments(list: &[&[u8]]) -> Vec<u8> {
    let mut b = 0u32.to_le_bytes().to_vec(); // empty vendor string
    b.extend((list.len() as u32).to_le_bytes());
    for c in list {
        b.extend((c.len() as u32).to_le_bytes());
        b.extend(*c);
    }
    b
}

fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let mut n = [0u8; 3];
        n[..c.len()].copy_from_slice(c);
        let v = u32::from_be_bytes([0, n[0], n[1], n[2]]);
        for i in 0..4 {
            out.push(if i <= c.len() {
                A[(v >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

#[test]
fn i03_flac_comment_length_is_not_trusted() {
    let mut body = 0u32.to_le_bytes().to_vec();
    body.extend(1u32.to_le_bytes());
    body.extend(HUGE.to_le_bytes());
    assert_ignored(with_block(VORBIS_COMMENT, &body));
}

#[test]
fn i03_flac_picture_lengths_are_not_trusted() {
    // picture type, then a media-type length that is far larger than the block.
    let mut body = 3u32.to_be_bytes().to_vec();
    body.extend(HUGE.to_be_bytes());
    assert_ignored(with_block(PICTURE, &body));
}

#[test]
fn i03_flac_picture_inside_comment_is_not_trusted() {
    let mut picture = 3u32.to_be_bytes().to_vec();
    picture.extend(HUGE.to_be_bytes());
    let tag = format!("METADATA_BLOCK_PICTURE={}", base64(&picture));
    assert_ignored(with_block(VORBIS_COMMENT, &comments(&[tag.as_bytes()])));
}

#[test]
fn i03_flac_other_unused_blocks_are_not_parsed() {
    assert_ignored(with_block(APPLICATION, b"abcdjunk"));
    assert_ignored(with_block(CUESHEET, &[0xff; 64]));
}

#[test]
fn i03_flac_block_longer_than_file_is_malformed() {
    let mut img = fixture();
    img.truncate(42);
    img[4] &= 0x7f;
    img.extend([0x80 | VORBIS_COMMENT, 0xff, 0xff, 0xff]);
    let (r, largest) = decode(img);
    assert!(matches!(r, Err(SourceError::Malformed(_))), "{r:?}");
    assert!(largest <= CAP, "allocated {largest} bytes in one request");
}

#[test]
fn i03_flac_file_path_is_covered_too() {
    let mut body = 0u32.to_le_bytes().to_vec();
    body.extend(1u32.to_le_bytes());
    body.extend(HUGE.to_le_bytes());
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("hostile.flac");
    std::fs::write(&p, with_block(VORBIS_COMMENT, &body)).unwrap();
    LARGEST.with(|l| l.set(0));
    let r = FileSource::open(&p);
    let largest = LARGEST.with(Cell::get);
    assert!(largest <= CAP, "allocated {largest} bytes in one request");
    assert!(r.is_ok(), "{:?}", r.err());
}

/// Found by fuzzing: symphonia 0.5.5 overflows in its LPC predictor on this file. With overflow
/// checks that panics and must stay inside the source; without them decoding carries on to a later
/// frame it rejects. Either way the call returns an error.
#[test]
fn i03_flac_decoder_panic_is_an_error() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ingest/decoder_panic.flac");
    let (r, largest) = decode(std::fs::read(p).unwrap());
    assert!(
        matches!(
            r,
            Err(SourceError::Malformed(_) | SourceError::Unsupported(_))
        ),
        "{r:?}"
    );
    assert!(largest <= CAP, "allocated {largest} bytes in one request");
}
