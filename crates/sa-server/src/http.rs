//! Router: REST mirror, `/ws`, `/healthz`, static web viewer.

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use sa_core::limits::MAX_WS_MESSAGE;
use sa_core::{AnalyzerConfig, FrameKind, SourceInfo};
use sa_proto::{RecordAction, RecordFormat, RecordingInfo, ServerMsg, StreamState};
use serde::{Deserialize, Serialize};
use tower_http::cors::CorsLayer;
use tower_http::services::ServeDir;

use crate::hub::{ClientStatus, Hub, HubError, SourceStatus};
use crate::{ServerConfig, ct_eq};

#[derive(Clone)]
pub(crate) struct AppState {
    pub cfg: Arc<ServerConfig>,
    pub hub: Hub,
}

pub(crate) fn router(cfg: ServerConfig, hub: Hub) -> Router {
    let state = AppState {
        cfg: Arc::new(cfg.clone()),
        hub,
    };
    let api = Router::new()
        .route("/api/sources", get(sources))
        .route("/api/open", post(open))
        .route("/api/configure", post(configure))
        .route("/api/status", get(status))
        .route("/api/schema", get(schema))
        .route("/api/snapshot", get(snapshot))
        .route("/api/pipeline.d2", get(pipeline))
        .route("/api/record", post(record).get(recordings))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_token));
    let mut app = Router::new()
        .merge(api)
        .route("/ws", get(crate::ws::handler))
        .route("/healthz", get(|| async { "ok\n" }));
    if let Some(dir) = &cfg.web_dir {
        app = app.fallback_service(ServeDir::new(dir).append_index_html_on_directories(true));
    }
    let mut app = app
        .layer(DefaultBodyLimit::max(MAX_WS_MESSAGE))
        .with_state(state);
    if let Some(origin) = cfg
        .cors
        .as_deref()
        .and_then(|o| HeaderValue::from_str(o).ok())
    {
        app = app.layer(
            CorsLayer::new()
                .allow_origin(origin)
                .allow_methods([Method::GET, Method::POST])
                .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION]),
        );
    }
    app
}

/// `Authorization: Bearer <token>`, compared in constant time.
pub(crate) fn bearer_ok(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|g| ct_eq(g.trim().as_bytes(), token.as_bytes()))
}

/// Browsers send `Origin`; it must match `Host` (same origin) or the `--cors` origin.
/// Non-browser clients send no `Origin` and are allowed (they are gated by the token).
pub(crate) fn origin_ok(headers: &HeaderMap, cors: Option<&str>) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    if cors == Some(origin) {
        return true;
    }
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    match (origin.split_once("://"), host) {
        (Some((_, o)), Some(h)) => o.eq_ignore_ascii_case(h),
        _ => false,
    }
}

async fn require_token(State(app): State<AppState>, req: Request, next: Next) -> Response {
    if let Some(t) = &app.cfg.token
        && !bearer_ok(req.headers(), t)
    {
        return api_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or wrong token",
        );
    }
    next.run(req).await
}

fn api_err(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(ServerMsg::Error {
            code: code.into(),
            message: message.into(),
        }),
    )
        .into_response()
}

fn hub_err(e: HubError) -> Response {
    let status = match &e {
        HubError::UnknownStream(_) => StatusCode::NOT_FOUND,
        HubError::Forbidden(_) => StatusCode::FORBIDDEN,
        HubError::StreamIdsExhausted | HubError::ShuttingDown => StatusCode::SERVICE_UNAVAILABLE,
        HubError::NotRecording(_) => StatusCode::CONFLICT,
        _ => StatusCode::BAD_REQUEST,
    };
    api_err(status, e.code(), &e.to_string())
}

/// Open sources first, then the offerable presets not already open.
pub(crate) fn source_list(hub: &Hub) -> Vec<SourceInfo> {
    let mut items: Vec<SourceInfo> = hub.sources().into_iter().map(|s| s.info).collect();
    for p in sa_ingest::list_sources() {
        if !items.iter().any(|i| i.id == p.id) {
            items.push(p);
        }
    }
    items
}

async fn sources(State(app): State<AppState>) -> Json<ServerMsg> {
    Json(ServerMsg::Sources {
        items: source_list(&app.hub),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenReq {
    uri: String,
}

async fn open(State(app): State<AppState>, Json(req): Json<OpenReq>) -> Response {
    let hub = app.hub.clone();
    match tokio::task::spawn_blocking(move || hub.open_remote(&req.uri)).await {
        Ok(Ok(o)) => Json(ServerMsg::Opened {
            source: o.source,
            stream_ids: o.stream_ids,
        })
        .into_response(),
        Ok(Err(e)) => hub_err(e),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            &e.to_string(),
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigureReq {
    stream_id: u16,
    config: AnalyzerConfig,
}

async fn configure(State(app): State<AppState>, Json(req): Json<ConfigureReq>) -> Response {
    match app.hub.configure(req.stream_id, req.config) {
        Ok(changed) => Json(ServerMsg::Status {
            state: app
                .hub
                .stream_state(req.stream_id)
                .unwrap_or(StreamState::Running),
            message: Some(if changed { "configured" } else { "unchanged" }.into()),
            stats: None,
        })
        .into_response(),
        Err(e) => hub_err(e),
    }
}

#[derive(Serialize)]
struct StatusBody {
    server_version: &'static str,
    sources: Vec<SourceStatus>,
    clients: Vec<ClientStatus>,
    evicted_clients: u64,
}

async fn status(State(app): State<AppState>) -> Json<StatusBody> {
    Json(StatusBody {
        server_version: env!("CARGO_PKG_VERSION"),
        sources: app.hub.sources(),
        clients: app.hub.clients(),
        evicted_clients: app.hub.evicted_total(),
    })
}

async fn schema() -> Response {
    (
        [(header::CONTENT_TYPE, "application/schema+json")],
        sa_proto::control_schema_json(),
    )
        .into_response()
}

#[derive(Deserialize)]
struct SnapshotQ {
    #[serde(default)]
    stream: u16,
}

/// JSON form of a `SpectrumFrame` (used by `/api/snapshot` and `hertzscape analyze`).
#[derive(Serialize)]
pub struct FrameJson<'a> {
    pub kind: FrameKind,
    pub stream_id: u16,
    pub seq: u64,
    pub t_ns: u64,
    pub f_start_hz: f64,
    pub f_step_hz: f64,
    pub complex_source: bool,
    pub fftshifted: bool,
    pub overload: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub band_edges_hz: Option<&'a [f64]>,
    pub data: &'a [f32],
}

impl<'a> From<&'a sa_core::SpectrumFrame> for FrameJson<'a> {
    fn from(f: &'a sa_core::SpectrumFrame) -> Self {
        Self {
            kind: f.kind,
            stream_id: f.stream_id,
            seq: f.seq,
            t_ns: f.t_ns,
            f_start_hz: f.f_start_hz,
            f_step_hz: f.f_step_hz,
            complex_source: f.complex_source,
            fftshifted: f.fftshifted,
            overload: f.overload,
            band_edges_hz: f.band_edges_hz.as_deref(),
            data: &f.data,
        }
    }
}

async fn snapshot(State(app): State<AppState>, Query(q): Query<SnapshotQ>) -> Response {
    if !app.hub.has_stream(q.stream) {
        return hub_err(HubError::UnknownStream(q.stream));
    }
    let frames = app.hub.snapshot(q.stream);
    let body = serde_json::json!({
        "stream_id": q.stream,
        "frames": frames.iter().map(|f| FrameJson::from(&**f)).collect::<Vec<_>>(),
    });
    Json(body).into_response()
}

async fn pipeline(State(app): State<AppState>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        crate::d2::pipeline_d2(&app.hub.pipeline()),
    )
        .into_response()
}

/// Body of `POST /api/record`: the `record` control message without `op`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordReq {
    stream_id: u16,
    action: RecordAction,
    #[serde(default)]
    format: Option<RecordFormat>,
    #[serde(default)]
    max_s: Option<f64>,
}

/// Shared by `POST /api/record` and the `record` control message (blocking: creates files).
pub(crate) fn do_record(
    hub: &Hub,
    stream_id: u16,
    action: RecordAction,
    format: Option<RecordFormat>,
    max_s: Option<f64>,
) -> Result<RecordingInfo, HubError> {
    match action {
        RecordAction::Start => hub.record_start(stream_id, format, max_s),
        RecordAction::Stop => hub.record_stop(stream_id),
    }
}

async fn record(State(app): State<AppState>, Json(req): Json<RecordReq>) -> Response {
    let hub = app.hub.clone();
    let r = tokio::task::spawn_blocking(move || {
        do_record(&hub, req.stream_id, req.action, req.format, req.max_s)
    })
    .await;
    match r {
        Ok(Ok(recording)) => Json(ServerMsg::Recording { recording }).into_response(),
        Ok(Err(e)) => hub_err(e),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            &e.to_string(),
        ),
    }
}

#[derive(Serialize)]
struct RecordingsBody {
    recordings: Vec<RecordingInfo>,
}

async fn recordings(State(app): State<AppState>) -> Json<RecordingsBody> {
    Json(RecordingsBody {
        recordings: app.hub.recordings(),
    })
}
