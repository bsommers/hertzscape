//! Golden `GLF1` fixtures for cross-language decoders (web TS decoder, P-05).
//! Written by `cargo run -p sa-proto --bin gen-fixtures -- tests/fixtures/frames`.
//!
//! Each `<name>.glf` has a `<name>.json` sidecar with the expected decoded values.
//! `seq` and `t_ns` are decimal strings (u64 exceeds JS safe integers); all floats are exactly
//! representable so a JSON number compares equal after `Math.fround` (f32) or as-is (f64).
//!
//! Wire v1.1 (T13): every fixture is encoded with `ver_minor` 1 except `peaks_v1_0`, which is
//! byte-for-byte what a v1.0 encoder emitted (ver_minor 0, no TLV 4). `peaks_f64` carries TLV 4
//! with frequencies that f32 cannot represent, so a decoder that ignores TLV 4 visibly differs.

use crate::frame::{FLAG_TLVS, encode_with_stats};
use sa_core::{FrameKind, SpectrumFrame};
use serde_json::{Value, json};

const STATS: &str = r#"{"frames_out":42,"sanitized_samples":3,"dropped_blocks":1}"#;

fn base(kind: FrameKind, data: Vec<f32>) -> SpectrumFrame {
    SpectrumFrame::new(kind, data)
        .with_seq((1u64 << 40) + kind as u64)
        .with_t_ns(1_234_567_890_123 + kind as u64)
        .with_stream_id(kind as u16 - 1)
}

/// `peaks_f64` frequencies: exact in f64, not representable in f32 (f32 spacing at 1e8 is 8 Hz).
pub const PEAKS_F64_HZ: [f64; 3] = [100_000_001.5, 433_920_000.25, 1_575_420_000.125];

/// The frames behind the fixtures: (name, frame, stats TLV, raw extra TLVs appended).
fn cases() -> Vec<(&'static str, SpectrumFrame, Option<&'static str>, Vec<u8>)> {
    let mut power = base(
        FrameKind::PowerDb,
        (0..64).map(|i| -120.0 + 1.5 * i as f32).collect(),
    );
    power.f_start_hz = -1_200_000.0;
    power.f_step_hz = 37_500.0;
    power.complex_source = true;
    power.fftshifted = true;

    let mut bands = base(FrameKind::BandsDb, vec![-30.5, -24.0, -18.25, -40.0]);
    bands.f_start_hz = 0.0;
    bands.f_step_hz = 250.0;

    let peaks = base(
        FrameKind::Peaks,
        vec![1000.0, -3.0, 2000.0, -9.5, 3000.0, -15.75],
    );

    let mut peaks_f64 = base(
        FrameKind::Peaks,
        vec![
            PEAKS_F64_HZ[0] as f32,
            -3.0,
            PEAKS_F64_HZ[1] as f32,
            -9.5,
            PEAKS_F64_HZ[2] as f32,
            -15.75,
        ],
    );
    peaks_f64.seq += 100;
    peaks_f64.complex_source = true;
    peaks_f64.peak_hz_f64 = Some(PEAKS_F64_HZ.to_vec());

    // What a v1.0 encoder sent for the same peaks: f32 hz only (ver_minor patched to 0 below).
    let mut peaks_v1_0 = peaks_f64.clone();
    peaks_v1_0.seq += 1;
    peaks_v1_0.peak_hz_f64 = None;

    let time = base(
        FrameKind::TimeSamples,
        (0..32).map(|i| ((i % 8) as f32 - 4.0) / 4.0).collect(),
    );

    let mut iq = base(
        FrameKind::IqPoints,
        vec![0.5, -0.5, -0.25, 0.75, 1.0, 0.0, 0.0, -1.0],
    );
    iq.complex_source = true;

    let mut edges = base(FrameKind::BandsDb, vec![-12.0, -6.5, -3.25]);
    edges.seq += 100;
    edges.band_edges_hz = Some(vec![20.0, 200.0, 2000.0, 20000.0]);

    let mut unknown = base(FrameKind::PowerDb, vec![-1.0, -2.0, -3.0, -4.0]);
    unknown.seq += 200;
    unknown.f_step_hz = 10.0;
    unknown.overload = true;
    let mut extra = Vec::new();
    extra.extend_from_slice(&0x7f00u16.to_le_bytes());
    extra.extend_from_slice(&6u16.to_le_bytes());
    extra.extend_from_slice(b"future");

    vec![
        ("power_db", power, None, vec![]),
        ("bands_db", bands, None, vec![]),
        ("peaks", peaks, None, vec![]),
        ("peaks_f64", peaks_f64, None, vec![]),
        ("peaks_v1_0", peaks_v1_0, None, vec![]),
        ("time_samples", time, None, vec![]),
        ("iq_points", iq, None, vec![]),
        ("bands_db_edges", edges, None, vec![]),
        ("unknown_tlv", unknown, Some(STATS), extra),
    ]
}

fn kind_name(k: FrameKind) -> Value {
    serde_json::to_value(k).expect("FrameKind serializes")
}

/// (name, `.glf` bytes, `.json` sidecar text) for every golden fixture.
pub fn golden_files() -> Vec<(&'static str, Vec<u8>, String)> {
    cases()
        .into_iter()
        .map(|(name, f, stats, extra)| {
            let mut bytes = encode_with_stats(&f, stats).expect("fixture within limits");
            if !extra.is_empty() {
                bytes[7] |= FLAG_TLVS;
                bytes.extend_from_slice(&extra);
            }
            if name.ends_with("_v1_0") {
                bytes[5] = 0;
            }
            let mut sidecar = json!({
                "file": format!("{name}.glf"),
                "byte_len": bytes.len(),
                "seq": f.seq.to_string(),
                "t_ns": f.t_ns.to_string(),
                "stream_id": f.stream_id,
                "kind": kind_name(f.kind),
                "kind_u8": f.kind as u8,
                "ver_minor": bytes[5],
                "f_start_hz": f.f_start_hz,
                "f_step_hz": f.f_step_hz,
                "complex_source": f.complex_source,
                "fftshifted": f.fftshifted,
                "overload": f.overload,
                "band_edges_hz": f.band_edges_hz,
                "peak_hz_f64": f.peak_hz_f64,
                "stats_json": stats,
                "data": f.data,
            });
            // Sorted keys whatever `serde_json/preserve_order` feature unification decides.
            sidecar.sort_all_objects();
            let mut text = serde_json::to_string_pretty(&sidecar).expect("json");
            text.push('\n');
            (name, bytes, text)
        })
        .collect()
}
