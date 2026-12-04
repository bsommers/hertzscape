//! `POST /api/record` and the `record` control message: server-side raw recording confined to
//! the configured record directory.
mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::*;
use sa_proto::{ClientMsg, RecordAction, RecordFormat, ServerMsg};
use sa_server::{HubOptions, RecordPolicy, ServerConfig};

fn record_dir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("hz-rec-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn opts(dir: Option<PathBuf>) -> HubOptions {
    HubOptions {
        default_config: fast_config(),
        record: RecordPolicy {
            dir,
            ..RecordPolicy::default()
        },
        ..HubOptions::default()
    }
}

fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {body}"))
}

fn files_in(d: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

// cap:record
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn x01_cap_record_rest_start_stop() {
    let dir = record_dir("rest");
    let srv = start(opts(Some(dir.clone())), ServerConfig::default()).await;
    let (st, body) = http(
        srv.addr,
        "POST",
        "/api/open",
        &[],
        r#"{"uri":"gen:sine?f=1000"}"#,
    )
    .await;
    assert_eq!(st, 200, "{body}");
    let sid = json(&body)["stream_ids"][0].as_u64().unwrap();

    let (st, body) = http(
        srv.addr,
        "POST",
        "/api/record",
        &[],
        &format!(r#"{{"stream_id":{sid},"action":"start"}}"#),
    )
    .await;
    assert_eq!(st, 200, "{body}");
    let r = json(&body);
    assert_eq!(r["op"], "recording");
    assert_eq!(r["recording"]["active"], true);
    assert_eq!(
        r["recording"]["format"], "wav",
        "real source defaults to wav"
    );
    let file = r["recording"]["file"].as_str().unwrap().to_string();
    assert!(
        file.starts_with(&format!("hertzscape-s{sid}-")) && file.ends_with(".wav"),
        "{file}"
    );
    assert!(!file.contains('/') && !file.contains(".."));
    // Idempotent start: same recording.
    let (_, body) = http(
        srv.addr,
        "POST",
        "/api/record",
        &[],
        &format!(r#"{{"stream_id":{sid},"action":"start"}}"#),
    )
    .await;
    assert_eq!(json(&body)["recording"]["file"], file.as_str());

    tokio::time::sleep(Duration::from_millis(400)).await;
    let (st, body) = http(srv.addr, "GET", "/api/record", &[], "").await;
    assert_eq!(st, 200);
    assert_eq!(json(&body)["recordings"][0]["file"], file.as_str());
    let (_, body) = http(srv.addr, "GET", "/api/status", &[], "").await;
    assert_eq!(json(&body)["sources"][0]["recording"]["active"], true);

    let (st, body) = http(
        srv.addr,
        "POST",
        "/api/record",
        &[],
        &format!(r#"{{"stream_id":{sid},"action":"stop"}}"#),
    )
    .await;
    assert_eq!(st, 200, "{body}");
    let r = json(&body)["recording"].clone();
    assert_eq!(r["active"], false);
    assert_eq!(r["message"], "stopped");
    let samples = r["samples"].as_u64().unwrap();
    assert!(samples >= 4_800, "{samples} samples after 0.4 s");
    assert_eq!(files_in(&dir), vec![file.clone()]);
    let bytes = std::fs::read(dir.join(&file)).unwrap();
    assert_eq!(bytes.len() as u64, 44 + samples * 4);
    // Readable back through ingest, at the source's rate.
    let mut s = sa_ingest::open_source(&format!("file:{}", dir.join(&file).display())).unwrap();
    assert_eq!(s.info().sample_rate, 48_000.0);
    assert!(s.read(1024).unwrap().is_some());
    // Stopping again returns the final state.
    let (st, body) = http(
        srv.addr,
        "POST",
        "/api/record",
        &[],
        &format!(r#"{{"stream_id":{sid},"action":"stop"}}"#),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(json(&body)["recording"]["samples"].as_u64(), Some(samples));
}

// cap:record — over the control channel, with an automatic stop at `max_s`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn x01_cap_record_ws_max_duration() {
    let dir = record_dir("ws");
    let srv = start(opts(Some(dir.clone())), ServerConfig::default()).await;
    let mut ws = connect_hello(srv.addr).await;
    let ids = open(&mut ws, "gen:sine?f=1000&iq=1&fs=96000").await;
    send(
        &mut ws,
        &ClientMsg::Record {
            stream_id: ids[0],
            action: RecordAction::Start,
            format: None,
            max_s: Some(0.25),
        },
    )
    .await;
    let r = match recv_ctrl(&mut ws).await {
        ServerMsg::Recording { recording } => recording,
        other => panic!("expected recording, got {other:?}"),
    };
    assert!(r.active);
    assert_eq!(
        r.format,
        RecordFormat::Cf32,
        "complex source defaults to cf32"
    );
    assert_eq!(r.max_s, 0.25);
    // The server broadcasts the automatic stop.
    let done = loop {
        match recv_ctrl(&mut ws).await {
            ServerMsg::Recording { recording } if !recording.active => break recording,
            _ => {}
        }
    };
    assert_eq!(done.message.as_deref(), Some("max duration"));
    assert_eq!(done.samples, 24_000);
    assert_eq!(
        std::fs::metadata(dir.join(&r.file)).unwrap().len(),
        24_000 * 8
    );
    // Unknown stream and never-recorded stream.
    send(
        &mut ws,
        &ClientMsg::Record {
            stream_id: 999,
            action: RecordAction::Start,
            format: None,
            max_s: None,
        },
    )
    .await;
    match recv_ctrl(&mut ws).await {
        ServerMsg::Error { code, .. } => assert_eq!(code, "unknown_stream"),
        other => panic!("{other:?}"),
    }
}

/// Security: recording is off without a record dir, needs the token, accepts no client path,
/// validates caps, and never writes outside the record dir.
// cap:record
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn x01_cap_record_security() {
    // No --record-dir: forbidden.
    let srv = start(opts(None), ServerConfig::default()).await;
    http(srv.addr, "POST", "/api/open", &[], r#"{"uri":"gen:sine"}"#).await;
    let (st, body) = http(
        srv.addr,
        "POST",
        "/api/record",
        &[],
        r#"{"stream_id":0,"action":"start"}"#,
    )
    .await;
    assert_eq!(st, 403, "{body}");
    assert_eq!(json(&body)["code"], "forbidden");
    drop(srv);

    let dir = record_dir("sec");
    let srv = start(
        opts(Some(dir.clone())),
        ServerConfig {
            token: Some("tok".into()),
            ..ServerConfig::default()
        },
    )
    .await;
    let auth = [("Authorization", "Bearer tok")];
    let start_body = r#"{"stream_id":0,"action":"start"}"#;
    // Same auth as every other /api route.
    let (st, _) = http(srv.addr, "POST", "/api/record", &[], start_body).await;
    assert_eq!(st, 401);
    let (st, _) = http(
        srv.addr,
        "POST",
        "/api/record",
        &[("Authorization", "Bearer nope")],
        start_body,
    )
    .await;
    assert_eq!(st, 401);
    let (st, _) = http(srv.addr, "GET", "/api/record", &[], "").await;
    assert_eq!(st, 401);
    let (st, _) = http(
        srv.addr,
        "POST",
        "/api/open",
        &auth,
        r#"{"uri":"gen:sine"}"#,
    )
    .await;
    assert_eq!(st, 200);
    // No client-chosen paths or names: unknown fields are rejected.
    for bad in [
        r#"{"stream_id":0,"action":"start","path":"../../etc/x.wav"}"#,
        r#"{"stream_id":0,"action":"start","file":"/tmp/x.wav"}"#,
        r#"{"stream_id":0,"action":"start","format":"mp3"}"#,
        r#"{"stream_id":0,"action":"start","max_s":-1}"#,
        r#"{"stream_id":0,"action":"start","format":"cf32","max_s":0}"#,
    ] {
        let (st, body) = http(srv.addr, "POST", "/api/record", &auth, bad).await;
        assert!((400..500).contains(&st), "{bad}: {st} {body}");
    }
    assert!(files_in(&dir).is_empty(), "rejected requests created files");
    let (st, body) = http(
        srv.addr,
        "POST",
        "/api/record",
        &auth,
        r#"{"stream_id":0,"action":"stop"}"#,
    )
    .await;
    assert_eq!(st, 409, "{body}");
    assert_eq!(json(&body)["code"], "not_recording");
    let (st, _) = http(
        srv.addr,
        "POST",
        "/api/record",
        &auth,
        r#"{"stream_id":7,"action":"start"}"#,
    )
    .await;
    assert_eq!(st, 404);
    // A huge max_s is clamped to the server limit.
    let (st, body) = http(
        srv.addr,
        "POST",
        "/api/record",
        &auth,
        r#"{"stream_id":0,"action":"start","max_s":1e9}"#,
    )
    .await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(
        json(&body)["recording"]["max_s"].as_f64(),
        Some(RecordPolicy::default().max_seconds)
    );
    let (st, _) = http(
        srv.addr,
        "POST",
        "/api/record",
        &auth,
        r#"{"stream_id":0,"action":"stop"}"#,
    )
    .await;
    assert_eq!(st, 200);
    // Everything written stays inside the record dir, with generated names.
    for f in files_in(&dir) {
        assert!(
            f.starts_with("hertzscape-s0-") && f.ends_with(".wav"),
            "{f}"
        );
    }
    assert_eq!(files_in(&dir).len(), 1);
}

/// The byte cap stops a recording ("max size") even when the time cap is larger.
// cap:record
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn x01_cap_record_size_cap() {
    let dir = record_dir("size");
    let mut o = opts(Some(dir.clone()));
    o.record.max_bytes = 4_000 * 4;
    let srv = start(o, ServerConfig::default()).await;
    let hub = srv.hub.clone();
    let ids = hub.open("gen:sine").unwrap().stream_ids;
    let r = hub.record_start(ids[0], None, None).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let done = loop {
        let cur = hub.recordings().pop().unwrap();
        if !cur.active {
            break cur;
        }
        assert!(std::time::Instant::now() < deadline, "size cap never hit");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(done.message.as_deref(), Some("max size"));
    assert_eq!(done.samples, 4_000);
    assert_eq!(
        std::fs::metadata(dir.join(&r.file)).unwrap().len(),
        44 + 16_000
    );
}
