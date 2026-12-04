//! P-04: generated artifacts match the checked-in copies; control messages behave per contract.
use sa_core::FrameKind;
use sa_core::limits::MAX_WS_MESSAGE;
use sa_proto::{
    ClientMsg, ControlError, ServerMsg, StreamState, control_schema_json, parse_client,
};
use std::path::PathBuf;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn p04_schema_matches_checked_in() {
    let path = repo().join("specs/001-neon-spectrum/contracts/control.schema.json");
    let on_disk = std::fs::read_to_string(&path).expect("control.schema.json missing");
    assert_eq!(
        on_disk,
        control_schema_json(),
        "regenerate: cargo run -p sa-proto --bin gen-schema -- {}",
        path.display()
    );
}

#[test]
fn p04_schema_is_stable() {
    assert_eq!(control_schema_json(), control_schema_json());
    let v: serde_json::Value = serde_json::from_str(&control_schema_json()).unwrap();
    let defs = v["definitions"].as_object().unwrap();
    assert!(defs.contains_key("ClientMsg") && defs.contains_key("ServerMsg"));
}

#[test]
fn p04_golden_fixtures_match_checked_in() {
    let dir = repo().join("tests/fixtures/frames");
    for (name, bytes, sidecar) in sa_proto::fixtures::golden_files() {
        let glf = std::fs::read(dir.join(format!("{name}.glf"))).expect("fixture missing");
        assert_eq!(glf, bytes, "{name}.glf drifted; run gen-fixtures");
        let json = std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap();
        assert_eq!(json, sidecar, "{name}.json drifted; run gen-fixtures");
    }
}

#[test]
fn p04_fixtures_cover_every_kind_and_tlvs() {
    let files = sa_proto::fixtures::golden_files();
    for k in 1..=5u8 {
        assert!(
            files.iter().any(|(_, b, _)| b[6] == k),
            "no fixture for kind {k}"
        );
    }
    for (_, b, _) in &files {
        sa_proto::decode(b).unwrap();
    }
    assert!(files.iter().any(|(n, _, _)| n.contains("edges")));
    assert!(files.iter().any(|(n, _, _)| n.contains("unknown_tlv")));
}

#[test]
fn p04_client_messages_parse() {
    let cases = [
        r#"{"op":"hello","token":"t","client":"web","version":"1"}"#,
        r#"{"op":"list_sources"}"#,
        r#"{"op":"open","uri":"gen:sine?f=1000"}"#,
        r#"{"op":"configure","stream_id":0,"config":{"fft_size":1024}}"#,
        r#"{"op":"subscribe","stream_ids":[0],"kinds":["power_db","bands_db"],"max_bins":2048}"#,
        r#"{"op":"pause"}"#,
        r#"{"op":"resume"}"#,
        r#"{"op":"seek","t_s":12.5}"#,
        r#"{"op":"record","stream_id":0,"action":"start","format":"wav","max_s":10.0}"#,
        r#"{"op":"record","stream_id":1,"action":"stop"}"#,
    ];
    for c in cases {
        let m = parse_client(c).unwrap_or_else(|e| panic!("{c}: {e}"));
        // Round-trip through serde.
        let again = parse_client(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(m, again);
    }
    match parse_client(cases[4]).unwrap() {
        ClientMsg::Subscribe {
            stream_ids,
            kinds,
            max_bins,
        } => {
            assert_eq!(stream_ids, vec![0]);
            assert_eq!(kinds, vec![FrameKind::PowerDb, FrameKind::BandsDb]);
            assert_eq!(max_bins, Some(2048));
        }
        m => panic!("{m:?}"),
    }
}

#[test]
fn p04_client_rejects_unknown_fields_and_ops() {
    for bad in [
        r#"{"op":"pause","extra":1}"#,
        r#"{"op":"open","uri":"x","evil":true}"#,
        r#"{"op":"nope"}"#,
        r#"{"op":"record","stream_id":0,"action":"start","path":"/etc/passwd"}"#,
        r#"{"op":"record","stream_id":0,"action":"start","format":"mp3"}"#,
        r#"{"uri":"x"}"#,
        r#"{"op":"hello","token":"t","client":"netscape","version":"1"}"#,
        "not json",
    ] {
        assert!(
            matches!(parse_client(bad), Err(ControlError::Json(_))),
            "{bad}"
        );
    }
}

#[test]
fn p04_client_message_size_cap() {
    let big = format!(r#"{{"op":"open","uri":"{}"}}"#, "a".repeat(MAX_WS_MESSAGE));
    assert_eq!(parse_client(&big), Err(ControlError::TooLarge(big.len())));
}

#[test]
fn p04_server_messages_serialize() {
    let m = ServerMsg::Status {
        state: StreamState::Running,
        message: None,
        stats: Some(Default::default()),
    };
    let s = serde_json::to_string(&m).unwrap();
    assert!(s.starts_with(r#"{"op":"status","state":"running""#), "{s}");
    assert_eq!(serde_json::from_str::<ServerMsg>(&s).unwrap(), m);
    let e = ServerMsg::Error {
        code: "bad_request".into(),
        message: "x".into(),
    };
    assert_eq!(
        serde_json::to_string(&e).unwrap(),
        r#"{"op":"error","code":"bad_request","message":"x"}"#
    );
    let h = serde_json::to_string(&ServerMsg::HelloOk {
        server_version: "0.1.0".into(),
    })
    .unwrap();
    assert_eq!(h, r#"{"op":"hello_ok","server_version":"0.1.0"}"#);
}
