//! P-02: hostile input yields DecodeError, never panics, never allocates beyond the input size.
use proptest::prelude::*;
use sa_core::limits::{MAX_FRAME_VALUES, MAX_WS_MESSAGE};
use sa_core::{FrameKind, SpectrumFrame};
use sa_proto::{DecodeError, EncodeError, decode, decode_ext, encode, try_encode};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Records the largest single allocation made on a thread while it is "armed".
struct Tracking;
thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}
static TOTAL_ARMED_CALLS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Tracking {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        note(n);
        unsafe { System.realloc(p, l, n) }
    }
}
fn note(size: usize) {
    let _ = ARMED.try_with(|a| {
        if a.get() {
            TOTAL_ARMED_CALLS.fetch_add(1, Ordering::Relaxed);
            let _ = PEAK.try_with(|p| p.set(p.get().max(size)));
        }
    });
}
#[global_allocator]
static A: Tracking = Tracking;

/// Runs `decode_ext` and returns (result, largest single allocation in bytes).
fn decode_measured(b: &[u8]) -> (Result<sa_proto::Decoded, DecodeError>, usize) {
    PEAK.with(|p| p.set(0));
    ARMED.with(|a| a.set(true));
    let r = decode_ext(b);
    ARMED.with(|a| a.set(false));
    (r, PEAK.with(|p| p.get()))
}

fn good() -> Vec<u8> {
    encode(&SpectrumFrame {
        seq: 1,
        t_ns: 2,
        stream_id: 0,
        kind: FrameKind::PowerDb,
        f_start_hz: 0.0,
        f_step_hz: 1.0,
        data: vec![1.0, 2.0, 3.0],
        complex_source: false,
        fftshifted: false,
        band_edges_hz: None,
        overload: false,
    })
}

fn set_n(b: &mut [u8], n: u32) {
    b[44..48].copy_from_slice(&n.to_le_bytes());
}

#[test]
fn p02_short() {
    assert_eq!(decode(&[]), Err(DecodeError::Short));
    assert_eq!(decode(&good()[..47]), Err(DecodeError::Short));
}

#[test]
fn p02_bad_magic() {
    let mut b = good();
    b[0] = b'X';
    assert_eq!(decode(&b), Err(DecodeError::Magic));
}

#[test]
fn p02_major_version_2() {
    let mut b = good();
    b[4] = 2;
    assert_eq!(decode(&b), Err(DecodeError::Version { major: 2 }));
}

#[test]
fn p02_minor_version_accepted() {
    let mut b = good();
    b[5] = 9;
    assert!(decode(&b).is_ok());
}

#[test]
fn p02_unknown_kind() {
    for k in [0u8, 6, 255] {
        let mut b = good();
        b[6] = k;
        assert_eq!(decode(&b), Err(DecodeError::Kind(k)));
    }
}

#[test]
fn p02_bins_u32_max_no_alloc() {
    let mut b = good();
    set_n(&mut b, u32::MAX);
    let (r, peak) = decode_measured(&b);
    assert_eq!(
        r.map(|d| d.frame),
        Err(DecodeError::TooLarge { n: u32::MAX as u64 })
    );
    assert!(peak <= b.len(), "allocated {peak} bytes");
}

#[test]
fn p02_bins_cap_boundary() {
    let mut b = good();
    set_n(&mut b, MAX_FRAME_VALUES + 1);
    assert_eq!(
        decode(&b),
        Err(DecodeError::TooLarge {
            n: MAX_FRAME_VALUES as u64 + 1
        })
    );
    // At the cap, the count is legal; the message is just too short.
    set_n(&mut b, MAX_FRAME_VALUES);
    assert_eq!(decode(&b), Err(DecodeError::LengthMismatch));
}

/// Note: 48 + 4 * MAX_FRAME_VALUES exceeds MAX_WS_MESSAGE, so the 1 MiB message cap is the
/// binding limit: the largest legal frame carries (1 MiB - 48) / 4 = 262132 values.
#[test]
fn p02_max_frame_decodes() {
    let max_n = (MAX_WS_MESSAGE - 48) / 4;
    let mut f = SpectrumFrame {
        seq: 0,
        t_ns: 0,
        stream_id: 0,
        kind: FrameKind::PowerDb,
        f_start_hz: 0.0,
        f_step_hz: 1.0,
        data: vec![0.5; max_n],
        complex_source: false,
        fftshifted: false,
        band_edges_hz: None,
        overload: false,
    };
    let b = encode(&f);
    assert_eq!(b.len(), MAX_WS_MESSAGE);
    let (r, peak) = decode_measured(&b);
    assert_eq!(r.unwrap().frame.data.len(), max_n);
    assert!(peak <= b.len());
    f.data.push(0.5);
    assert_eq!(
        try_encode(&f),
        Err(EncodeError::MessageTooLarge(MAX_WS_MESSAGE + 4))
    );
    f.data = vec![0.0; MAX_FRAME_VALUES as usize + 1];
    assert_eq!(
        try_encode(&f),
        Err(EncodeError::TooManyValues(MAX_FRAME_VALUES as usize + 1))
    );
}

#[test]
fn p02_message_over_1mib() {
    let mut b = good();
    b.resize(MAX_WS_MESSAGE + 1, 0);
    b[7] |= 0b100;
    let (r, peak) = decode_measured(&b);
    assert_eq!(
        r.map(|d| d.frame),
        Err(DecodeError::TooLarge {
            n: MAX_WS_MESSAGE as u64 + 1
        })
    );
    assert!(peak <= 64, "allocated {peak} bytes before rejecting");
}

#[test]
fn p02_length_mismatch() {
    let mut b = good();
    set_n(&mut b, 4);
    assert_eq!(decode(&b), Err(DecodeError::LengthMismatch));
    // Trailing bytes without the TLV flag.
    let mut b = good();
    b.push(0);
    assert_eq!(decode(&b), Err(DecodeError::LengthMismatch));
}

#[test]
fn p02_bad_tlvs() {
    let tlv = |t: u16, len: u16, body: &[u8]| {
        let mut b = good();
        b[7] |= 0b100;
        b.extend_from_slice(&t.to_le_bytes());
        b.extend_from_slice(&len.to_le_bytes());
        b.extend_from_slice(body);
        b
    };
    // Truncated TLV header.
    let mut b = good();
    b[7] |= 0b100;
    b.extend_from_slice(&[1, 0]);
    assert_eq!(decode(&b), Err(DecodeError::BadTlv));
    // Length runs past the end.
    assert_eq!(decode(&tlv(99, 10, &[0; 4])), Err(DecodeError::BadTlv));
    // Band edges not a multiple of 8.
    assert_eq!(decode(&tlv(1, 7, &[0; 7])), Err(DecodeError::BadTlv));
    // Stats over 4 KiB.
    assert_eq!(
        decode(&tlv(2, 4097, &[b' '; 4097])),
        Err(DecodeError::BadTlv)
    );
    // Stats not UTF-8.
    assert_eq!(decode(&tlv(2, 2, &[0xff, 0xfe])), Err(DecodeError::BadTlv));
    // Overload with wrong length.
    assert_eq!(decode(&tlv(3, 0, &[])), Err(DecodeError::BadTlv));
    // Duplicate known TLV.
    let mut b = tlv(3, 1, &[1]);
    b.extend_from_slice(&[3, 0, 1, 0, 1]);
    assert_eq!(decode(&b), Err(DecodeError::BadTlv));
}

fn valid_prefix_then_noise() -> impl Strategy<Value = Vec<u8>> {
    (
        any::<u8>(),
        any::<u8>(),
        any::<u32>(),
        prop::collection::vec(any::<u8>(), 0..512),
    )
        .prop_map(|(kind, flags, n, rest)| {
            let mut b = good()[..48].to_vec();
            b[6] = kind % 7;
            b[7] = flags;
            // Mix tiny and huge counts.
            set_n(&mut b, if n % 2 == 0 { n % 130 } else { n });
            b.extend(rest);
            b
        })
}

fn mutated_good() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..8).prop_map(|muts| {
        let mut b = good();
        b[7] |= 0b100;
        b.extend_from_slice(&[1, 0, 16, 0]);
        b.extend_from_slice(&1.0f64.to_le_bytes());
        b.extend_from_slice(&2.0f64.to_le_bytes());
        for (i, v) in muts {
            let i = i.index(b.len());
            b[i] = v;
        }
        b
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

    #[test]
    fn p02_random_bytes_never_panic(b in prop::collection::vec(any::<u8>(), 0..1024)) {
        let (_r, peak) = decode_measured(&b);
        prop_assert!(peak <= b.len().max(64));
    }

    #[test]
    fn p02_noisy_header_never_panics(b in valid_prefix_then_noise()) {
        let (r, peak) = decode_measured(&b);
        prop_assert!(peak <= b.len());
        if let Ok(d) = r {
            prop_assert!(d.frame.data.len() <= MAX_FRAME_VALUES as usize);
        }
    }

    #[test]
    fn p02_mutated_frames_never_panic(b in mutated_good()) {
        let (_r, peak) = decode_measured(&b);
        prop_assert!(peak <= b.len());
    }
}
