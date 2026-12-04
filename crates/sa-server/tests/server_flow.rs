//! S-01 frame rate, S-05 idempotency, S-06 source faults, REST mirror.
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::*;
use sa_core::{Block, FrameKind, Samples, Source, SourceError, SourceInfo, SourceKind};
use sa_proto::{ClientMsg, ServerMsg, StreamState};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s01_frame_rate_from_gen_source() {
    let srv = start_default().await;
    let mut ws = connect_hello(srv.addr).await;
    let ids = open(&mut ws, "gen:sine?f=1000").await;
    assert_eq!(ids, vec![0]);
    subscribe(&mut ws, vec![0], None).await;
    // Warm up, then measure over 3 s of wall clock.
    collect_frames(&mut ws, Duration::from_millis(500)).await;
    let t = Duration::from_secs(3);
    let frames = collect_frames(&mut ws, t).await;
    let rate = frames.len() as f64 / t.as_secs_f64();
    assert!(
        (54.0..=66.0).contains(&rate),
        "rate {rate} fps not within 60 ±10%"
    );
    assert!(
        frames
            .iter()
            .all(|f| f.stream_id == 0 && f.kind == FrameKind::PowerDb)
    );
    assert_eq!(frames[0].data.len(), 513);

    // max_bins decimation (max-hold) is applied per client.
    subscribe(&mut ws, vec![0], Some(128)).await;
    collect_frames(&mut ws, Duration::from_millis(100)).await;
    let frames = collect_frames(&mut ws, Duration::from_millis(300)).await;
    let f = frames.last().expect("decimated frames");
    assert_eq!(f.data.len(), 128);
    let peak = f
        .data
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap()
        .0;
    let hz = f.f_start_hz + (peak as f64 + 0.5) * f.f_step_hz;
    assert!(
        (hz - 1000.0).abs() < 2.0 * f.f_step_hz,
        "decimated peak at {hz} Hz"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s05_idempotent_open_subscribe_configure() {
    let srv = start_default().await;
    let mut ws = connect_hello(srv.addr).await;
    let a = open(&mut ws, "gen:sine?f=500").await;
    let b = open(&mut ws, "gen:sine?f=500").await;
    assert_eq!(a, b, "re-open returns the same streams");
    assert_eq!(srv.hub.sources().len(), 1, "no duplicate source");

    subscribe(&mut ws, a.clone(), None).await;
    subscribe(&mut ws, a.clone(), None).await;
    collect_frames(&mut ws, Duration::from_millis(300)).await;
    let frames = collect_frames(&mut ws, Duration::from_secs(1)).await;
    let mut seqs: Vec<u64> = frames.iter().map(|f| f.seq).collect();
    let n = seqs.len();
    seqs.sort_unstable();
    seqs.dedup();
    assert_eq!(
        seqs.len(),
        n,
        "duplicate subscribe must not duplicate frames"
    );
    assert!((50..=70).contains(&n), "{n} frames in 1 s");

    let cfg = sa_core::AnalyzerConfig {
        fft_size: 2048,
        ..fast_config()
    };
    for expect in ["configured", "unchanged", "unchanged"] {
        send(
            &mut ws,
            &ClientMsg::Configure {
                stream_id: a[0],
                config: cfg.clone(),
            },
        )
        .await;
        match recv_ctrl(&mut ws).await {
            ServerMsg::Status { message, .. } => assert_eq!(message.as_deref(), Some(expect)),
            other => panic!("{other:?}"),
        }
    }
    // REST configure with the same config is also a no-op.
    let body = serde_json::json!({"stream_id": a[0], "config": cfg}).to_string();
    let (st, resp) = http(srv.addr, "POST", "/api/configure", &[], &body).await;
    assert_eq!(st, 200, "{resp}");
    assert!(resp.contains("unchanged"), "{resp}");
    let s = srv.hub.sources();
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].stream_ids, a);
    assert_eq!(s[0].config.fft_size, 2048);
    collect_frames(&mut ws, Duration::from_millis(300)).await;
    let f = collect_frames(&mut ws, Duration::from_millis(300)).await;
    assert_eq!(f.last().unwrap().data.len(), 1025, "new fft size applied");
}

// cap:configure cap:zoom — `configure` carries `zoom` (T14); frames then describe the zoomed band
// and an out-of-band zoom is refused in the reply (Z-04).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn configure_zoom_over_control_channel() {
    let srv = start_default().await;
    let mut ws = connect_hello(srv.addr).await;
    let a = open(&mut ws, "gen:sine?f=1000").await;
    subscribe(&mut ws, a.clone(), None).await;
    let cfg = sa_core::AnalyzerConfig {
        fft_size: 256,
        zoom: Some(sa_core::Zoom {
            center_hz: 1000.0,
            span_hz: 4000.0,
        }),
        ..fast_config()
    };
    send(
        &mut ws,
        &ClientMsg::Configure {
            stream_id: a[0],
            config: cfg.clone(),
        },
    )
    .await;
    match recv_ctrl(&mut ws).await {
        ServerMsg::Status { message, .. } => assert_eq!(message.as_deref(), Some("configured")),
        other => panic!("{other:?}"),
    }
    collect_frames(&mut ws, Duration::from_millis(400)).await;
    let f = collect_frames(&mut ws, Duration::from_millis(600)).await;
    let p = f
        .iter()
        .rev()
        .find(|f| f.kind == sa_core::FrameKind::PowerDb)
        .expect("zoomed PowerDb frame");
    assert!(p.complex_source && p.fftshifted);
    assert_eq!(p.data.len(), 256);
    // 48 kHz / floor(48k / 4k) = 4 kHz decimated band centred on 1 kHz
    assert_eq!(p.f_step_hz, 4000.0 / 256.0);
    assert_eq!(p.f_start_hz, 1000.0 - 2000.0);

    let bad = sa_core::AnalyzerConfig {
        zoom: Some(sa_core::Zoom {
            center_hz: 30_000.0,
            span_hz: 1000.0,
        }),
        ..cfg
    };
    send(
        &mut ws,
        &ClientMsg::Configure {
            stream_id: a[0],
            config: bad,
        },
    )
    .await;
    loop {
        match recv_ctrl(&mut ws).await {
            ServerMsg::Error { message, .. } => {
                assert!(message.contains("zoom"), "{message}");
                break;
            }
            ServerMsg::Status { .. } => continue,
            other => panic!("{other:?}"),
        }
    }
}

/// Emits a 1 kHz sine until `fail` is set, then errors.
struct FailingSource {
    info: SourceInfo,
    fail: Arc<AtomicBool>,
    seq: u64,
    pos: u64,
}

impl Source for FailingSource {
    fn info(&self) -> &SourceInfo {
        &self.info
    }
    fn read(&mut self, max: usize) -> Result<Option<Block>, SourceError> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(SourceError::Disconnected);
        }
        let n = max.min(4800);
        let data = (0..n)
            .map(|i| {
                ((self.pos + i as u64) as f32 * 2.0 * std::f32::consts::PI * 1000.0 / 48_000.0)
                    .sin()
            })
            .collect();
        let b = Block {
            seq: self.seq,
            t0_ns: self.pos * 1_000_000_000 / 48_000,
            sample_rate: 48_000.0,
            center_hz: 0.0,
            samples: Samples::Real { channels: 1, data },
        };
        self.seq += 1;
        self.pos += n as u64;
        Ok(Some(b))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s06_source_error_reported_server_stays_up() {
    let srv = start_default().await;
    let fail = Arc::new(AtomicBool::new(false));
    let src = FailingSource {
        info: SourceInfo {
            id: "fake:fail".into(),
            kind: SourceKind::Generator,
            sample_rate: 48_000.0,
            center_hz: 0.0,
            channels: 1,
            complex: false,
            seekable: false,
            duration_s: None,
        },
        fail: fail.clone(),
        seq: 0,
        pos: 0,
    };
    let o = srv.hub.open_boxed("fake:fail", Box::new(src)).unwrap();
    let mut ws = connect_hello(srv.addr).await;
    subscribe(&mut ws, o.stream_ids.clone(), None).await;
    assert!(
        !collect_frames(&mut ws, Duration::from_millis(400))
            .await
            .is_empty()
    );

    fail.store(true, Ordering::SeqCst);
    let msg = recv_ctrl(&mut ws).await;
    match msg {
        ServerMsg::Status { state, message, .. } => {
            assert_eq!(state, StreamState::Error);
            let m = message.unwrap();
            assert!(m.contains("fake:fail") && m.contains("disconnected"), "{m}");
        }
        other => panic!("expected error status, got {other:?}"),
    }
    assert_eq!(srv.hub.sources()[0].state, StreamState::Error);

    // Server stays up: health, REST status, and a new source over the same socket.
    assert_eq!(http(srv.addr, "GET", "/healthz", &[], "").await.0, 200);
    let (st, body) = http(srv.addr, "GET", "/api/status", &[], "").await;
    assert_eq!(st, 200);
    assert!(body.contains("\"error\""), "{body}");
    let ids = open(&mut ws, "gen:sine?f=2000").await;
    subscribe(&mut ws, ids.clone(), None).await;
    let frames = collect_frames(&mut ws, Duration::from_millis(500)).await;
    assert!(frames.iter().any(|f| f.stream_id == ids[0]));
}

/// S-07: a network source that drops (Disconnected) is retried, reported as reconnecting, and
/// resumes streaming on its own when the peer comes back (T12 found `serve` gave up for good).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s07_network_source_reconnects_after_disconnect() {
    let srv = start_default().await;
    let fail = Arc::new(AtomicBool::new(false));
    let src = FailingSource {
        info: SourceInfo {
            id: "fake:net".into(),
            kind: SourceKind::RtlTcp,
            sample_rate: 48_000.0,
            center_hz: 0.0,
            channels: 1,
            complex: false,
            seekable: false,
            duration_s: None,
        },
        fail: fail.clone(),
        seq: 0,
        pos: 0,
    };
    let o = srv.hub.open_boxed("fake:net", Box::new(src)).unwrap();
    let mut ws = connect_hello(srv.addr).await;
    subscribe(&mut ws, o.stream_ids.clone(), None).await;
    assert!(
        !collect_frames(&mut ws, Duration::from_millis(300))
            .await
            .is_empty()
    );

    fail.store(true, Ordering::SeqCst);
    match recv_ctrl(&mut ws).await {
        ServerMsg::Status { state, message, .. } => {
            assert_eq!(state, StreamState::Error);
            assert!(message.unwrap().contains("reconnecting"));
        }
        other => panic!("expected reconnecting status, got {other:?}"),
    }
    // Several retry periods pass with one status message, not one per retry.
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(srv.hub.sources()[0].state, StreamState::Error);

    fail.store(false, Ordering::SeqCst);
    match recv_ctrl(&mut ws).await {
        ServerMsg::Status { state, message, .. } => {
            assert_eq!(state, StreamState::Running, "{message:?}");
            assert!(message.unwrap().contains("reconnected"));
        }
        other => panic!("expected running status, got {other:?}"),
    }
    let frames = collect_frames(&mut ws, Duration::from_millis(400)).await;
    assert!(frames.iter().any(|f| f.stream_id == o.stream_ids[0]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rest_mirror_endpoints() {
    let srv = start_default().await;
    let (st, body) = http(
        srv.addr,
        "POST",
        "/api/open",
        &[],
        r#"{"uri":"gen:sine?f=1000"}"#,
    )
    .await;
    assert_eq!(st, 200, "{body}");
    let m: ServerMsg = serde_json::from_str(&body).unwrap();
    assert!(matches!(m, ServerMsg::Opened { ref stream_ids, .. } if stream_ids == &vec![0]));

    let (st, body) = http(srv.addr, "GET", "/api/sources", &[], "").await;
    assert_eq!(st, 200);
    assert!(body.contains("gen:sine"), "{body}");
    let (st, body) = http(srv.addr, "GET", "/api/schema", &[], "").await;
    assert_eq!(st, 200);
    assert_eq!(body, sa_proto::control_schema_json());

    tokio::time::sleep(Duration::from_millis(400)).await;
    let (st, body) = http(srv.addr, "GET", "/api/snapshot?stream=0", &[], "").await;
    assert_eq!(st, 200);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let frames = v["frames"].as_array().unwrap();
    assert!(
        frames
            .iter()
            .any(|f| f["kind"] == "power_db" && f["data"].as_array().unwrap().len() == 513)
    );
    assert_eq!(
        http(srv.addr, "GET", "/api/snapshot?stream=9", &[], "")
            .await
            .0,
        404
    );

    let _ws = connect_hello(srv.addr).await;
    let (st, d2) = http(srv.addr, "GET", "/api/pipeline.d2", &[], "").await;
    assert_eq!(st, 200);
    assert!(
        d2.contains("src_0:") && d2.contains("an_0 -> st_0") && d2.contains("cl_1:"),
        "{d2}"
    );

    let (st, _) = http(srv.addr, "POST", "/api/open", &[], r#"{"uri":"nope:x"}"#).await;
    assert_eq!(st, 400);
    let (st, _) = http(
        srv.addr,
        "POST",
        "/api/configure",
        &[],
        r#"{"stream_id":0,"config":{"fft_size":1000}}"#,
    )
    .await;
    assert_eq!(st, 400);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn static_web_dir_served() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("hertzscape-web-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("index.html"),
        "<!doctype html><title>HERTZSCAPE</title>",
    )
    .unwrap();
    let srv = start(
        sa_server::HubOptions::default(),
        sa_server::ServerConfig {
            web_dir: Some(dir.clone()),
            ..Default::default()
        },
    )
    .await;
    let (st, body) = http(srv.addr, "GET", "/", &[], "").await;
    assert_eq!(st, 200);
    assert!(body.contains("HERTZSCAPE"));
    let _ = std::fs::remove_dir_all(dir);
}
