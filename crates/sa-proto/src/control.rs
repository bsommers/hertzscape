//! Control channel: JSON text messages tagged by `"op"`. Unknown fields and ops are rejected.

use sa_core::limits::MAX_WS_MESSAGE;
use sa_core::{AnalyzerConfig, AnalyzerStats, FrameKind, SourceInfo};
use schemars::JsonSchema;
use schemars::r#gen::SchemaSettings;
use schemars::schema::{Metadata, RootSchema, SchemaObject, SubschemaValidation};
use schemars::visit::{Visitor, visit_schema_object};
use serde::{Deserialize, Serialize};

/// Which front-end is connecting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    Web,
    Client,
    Gpui,
    Electron,
    Cli,
}

/// Client → server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientMsg {
    /// First message on a connection. `token` is required when the server was started with one.
    Hello {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
        client: ClientKind,
        /// Protocol version; currently "1".
        version: String,
    },
    // Unit-like ops are empty struct variants so `deny_unknown_fields` applies to them too.
    ListSources {},
    /// Open a source by URI (e.g. `gen:sine?f=1000`). Answered by `opened`.
    Open {
        uri: String,
    },
    /// Replace the analyzer config of a stream. Idempotent.
    Configure {
        stream_id: u16,
        config: AnalyzerConfig,
    },
    /// Select streams and frame kinds; the server decimates to `max_bins` with max-hold.
    Subscribe {
        stream_ids: Vec<u16>,
        kinds: Vec<FrameKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bins: Option<u32>,
    },
    Pause {},
    Resume {},
    /// Seek a seekable source to `t_s` seconds.
    Seek {
        t_s: f64,
    },
    /// Start or stop recording the raw input samples of the source behind `stream_id` into the
    /// server's record directory (`hertzscape serve --record-dir`). The server picks the file
    /// name. Answered by `recording`. Same body (minus `op`) as `POST /api/record`.
    Record {
        stream_id: u16,
        action: RecordAction,
        /// File format; default `wav` for real sources, `cf32` for complex (IQ) sources.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<RecordFormat>,
        /// Stop automatically after this many seconds (capped by the server's limit).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_s: Option<f64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecordAction {
    Start,
    Stop,
}

/// Raw-sample file format: `cf32` = interleaved little-endian f32 I/Q; `wav` = 32-bit float WAV.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecordFormat {
    Cf32,
    Wav,
}

/// State of one server-side recording (reply to `record`, `GET /api/record`, `/api/status`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordingInfo {
    /// Streams of the recorded source (all of its channels are recorded).
    pub stream_ids: Vec<u16>,
    /// `true` while samples are still being written.
    pub active: bool,
    /// File name inside the server's record directory (never a path).
    pub file: String,
    pub format: RecordFormat,
    /// Sample frames (per channel) written so far.
    pub samples: u64,
    pub seconds: f64,
    /// Payload bytes written so far (excluding any header).
    pub bytes: u64,
    /// Effective duration cap in seconds.
    pub max_s: f64,
    /// Why the recording stopped (`stopped`, `max duration`, `max size`, `end of stream`, an
    /// I/O error, ...). Absent while active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Stream state reported by `status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StreamState {
    Running,
    Paused,
    Eof,
    Error,
}

/// Server → client.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerMsg {
    HelloOk {
        server_version: String,
    },
    Sources {
        items: Vec<SourceInfo>,
    },
    Opened {
        source: SourceInfo,
        stream_ids: Vec<u16>,
    },
    Status {
        state: StreamState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stats: Option<AnalyzerStats>,
    },
    /// Reply to `record`; also broadcast when a recording stops on its own (cap, end of stream).
    Recording {
        recording: RecordingInfo,
    },
    /// `code` is a stable snake_case identifier (e.g. `bad_request`, `unauthorized`, `limit`).
    Error {
        code: String,
        message: String,
    },
}

#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum ControlError {
    #[error("control message is {0} bytes (max 1 MiB)")]
    TooLarge(usize),
    #[error("invalid control message: {0}")]
    Json(String),
}

/// Parse a client control message. Input over `MAX_WS_MESSAGE` bytes is rejected unparsed.
pub fn parse_client(s: &str) -> Result<ClientMsg, ControlError> {
    if s.len() > MAX_WS_MESSAGE {
        return Err(ControlError::TooLarge(s.len()));
    }
    serde_json::from_str(s).map_err(|e| ControlError::Json(e.to_string()))
}

/// Sorts the keys of every embedded `serde_json::Value` (defaults, examples, enum/const values,
/// extensions). Without this the output depends on cargo feature unification: another workspace
/// member (gpui) enables `serde_json/preserve_order`, which keeps struct field order instead of
/// sorted keys, so `cargo test --workspace` and `cargo run -p sa-proto` disagreed.
struct SortEmbeddedJson;

impl Visitor for SortEmbeddedJson {
    fn visit_schema_object(&mut self, s: &mut SchemaObject) {
        if let Some(m) = s.metadata.as_mut() {
            m.default
                .iter_mut()
                .for_each(serde_json::Value::sort_all_objects);
            m.examples
                .iter_mut()
                .for_each(serde_json::Value::sort_all_objects);
        }
        s.enum_values
            .iter_mut()
            .flatten()
            .for_each(serde_json::Value::sort_all_objects);
        s.const_value
            .iter_mut()
            .for_each(serde_json::Value::sort_all_objects);
        s.extensions
            .values_mut()
            .for_each(serde_json::Value::sort_all_objects);
        visit_schema_object(self, s);
    }
}

/// The control-channel JSON Schema (draft-07): `anyOf [ClientMsg, ServerMsg]` with all
/// types under `definitions`. Pretty-printed with a trailing newline; ordering is stable.
pub fn control_schema_json() -> String {
    let mut generator = SchemaSettings::draft07().into_generator();
    let client = generator.subschema_for::<ClientMsg>();
    let server = generator.subschema_for::<ServerMsg>();
    let mut schema = SchemaObject {
        metadata: Some(Box::new(Metadata {
            title: Some("Hertzscape control channel".into()),
            description: Some(
                "WebSocket text messages, tagged by \"op\". See contracts/wire-frame.md.".into(),
            ),
            ..Default::default()
        })),
        subschemas: Some(Box::new(SubschemaValidation {
            any_of: Some(vec![client, server]),
            ..Default::default()
        })),
        ..Default::default()
    };
    schema.extensions.insert(
        "$comment".into(),
        "GENERATED by `cargo run -p sa-proto --bin gen-schema`; do not edit.".into(),
    );
    let mut root = RootSchema {
        meta_schema: generator.settings().meta_schema.clone(),
        schema,
        definitions: generator.take_definitions(),
    };
    SortEmbeddedJson.visit_root_schema(&mut root);
    let mut out = serde_json::to_string_pretty(&root).expect("schema serializes");
    out.push('\n');
    out
}
