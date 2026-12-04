//! `/ws`: hello + token, control ops, binary GLF1 frames out.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use sa_core::limits::{MAX_FRAME_VALUES, MAX_WS_MESSAGE};
use sa_core::{FrameKind, SpectrumFrame};
use sa_proto::{ClientMsg, ServerMsg, StreamState, parse_client};

use crate::http::{AppState, bearer_ok, origin_ok};
use crate::hub::{ClientQueue, Out, Subscription};

pub(crate) const CLOSE_NORMAL: u16 = 1000;
pub(crate) const CLOSE_PROTOCOL: u16 = 1002;
pub(crate) const CLOSE_POLICY: u16 = 1008;
pub(crate) const CLOSE_TOO_BIG: u16 = 1009;

/// Transport cap; anything over `MAX_WS_MESSAGE` but under this is closed with 1009 by us.
const TRANSPORT_MAX: usize = 4 * MAX_WS_MESSAGE;

pub(crate) async fn handler(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !origin_ok(&headers, app.cfg.cors.as_deref()) {
        return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    let mut pre_authed = false;
    if let Some(tok) = &app.cfg.token
        && headers.contains_key(header::AUTHORIZATION)
    {
        if !bearer_ok(&headers, tok) {
            return (StatusCode::UNAUTHORIZED, "bad token").into_response();
        }
        pre_authed = true;
    }
    let Some(slot) = app.hub.try_acquire_slot() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "too many clients").into_response();
    };
    ws.max_message_size(TRANSPORT_MAX)
        .max_frame_size(TRANSPORT_MAX)
        .on_upgrade(move |socket| async move {
            run(socket, app, peer, pre_authed).await;
            drop(slot);
        })
}

fn is_size_error(e: &axum::Error) -> bool {
    let s = e.to_string().to_ascii_lowercase();
    s.contains("too long") || s.contains("space limit") || s.contains("capacity")
}

async fn close_now(sink: &mut SplitSink<WebSocket, Message>, code: u16, reason: &str) {
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        sink.send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.to_string().into(),
        }))),
    )
    .await;
}

fn err_msg(code: &str, message: impl Into<String>) -> ServerMsg {
    ServerMsg::Error {
        code: code.into(),
        message: message.into(),
    }
}

async fn send_json(sink: &mut SplitSink<WebSocket, Message>, m: &ServerMsg) {
    let s = serde_json::to_string(m).expect("ServerMsg serializes");
    let _ = tokio::time::timeout(Duration::from_secs(2), sink.send(Message::Text(s))).await;
}

async fn run(socket: WebSocket, app: AppState, peer: SocketAddr, pre_authed: bool) {
    let (mut sink, mut stream) = socket.split();

    // Hello phase: the first message must be a valid `hello` (with the token when required).
    let first = tokio::time::timeout(app.cfg.hello_timeout, stream.next()).await;
    let text = match first {
        Err(_) => {
            send_json(&mut sink, &err_msg("timeout", "no hello received")).await;
            return close_now(&mut sink, CLOSE_POLICY, "hello timeout").await;
        }
        Ok(None) | Ok(Some(Ok(Message::Close(_)))) => return,
        Ok(Some(Err(e))) => {
            if is_size_error(&e) {
                close_now(&mut sink, CLOSE_TOO_BIG, "message too big").await;
            }
            return;
        }
        Ok(Some(Ok(Message::Text(s)))) => s,
        Ok(Some(Ok(_))) => {
            send_json(&mut sink, &err_msg("bad_request", "expected hello")).await;
            return close_now(&mut sink, CLOSE_PROTOCOL, "expected hello").await;
        }
    };
    if text.len() > MAX_WS_MESSAGE {
        return close_now(&mut sink, CLOSE_TOO_BIG, "message too big").await;
    }
    let kind = match parse_client(&text) {
        Ok(ClientMsg::Hello {
            token,
            client,
            version,
        }) => {
            let authed = match &app.cfg.token {
                None => true,
                Some(t) => {
                    pre_authed
                        || token
                            .as_deref()
                            .is_some_and(|g| crate::ct_eq(g.as_bytes(), t.as_bytes()))
                }
            };
            if !authed {
                send_json(
                    &mut sink,
                    &err_msg("unauthorized", "missing or wrong token"),
                )
                .await;
                return close_now(&mut sink, CLOSE_POLICY, "unauthorized").await;
            }
            if version != "1" {
                send_json(
                    &mut sink,
                    &err_msg(
                        "version",
                        format!("unsupported protocol version {version:?}"),
                    ),
                )
                .await;
                return close_now(&mut sink, CLOSE_PROTOCOL, "unsupported version").await;
            }
            client
        }
        Ok(_) => {
            send_json(
                &mut sink,
                &err_msg("bad_request", "first message must be hello"),
            )
            .await;
            return close_now(&mut sink, CLOSE_PROTOCOL, "expected hello").await;
        }
        Err(e) => {
            send_json(&mut sink, &err_msg("bad_request", e.to_string())).await;
            return close_now(&mut sink, CLOSE_PROTOCOL, "expected hello").await;
        }
    };

    let q = app.hub.register_client(peer, kind);
    q.push_ctrl(&ServerMsg::HelloOk {
        server_version: env!("CARGO_PKG_VERSION").to_string(),
    });
    let mut writer = tokio::spawn(writer(sink, q.clone()));
    let mut writer_done = false;

    loop {
        tokio::select! {
            m = stream.next() => match m {
                None | Some(Ok(Message::Close(_))) => {
                    q.push_close(CLOSE_NORMAL, "");
                    break;
                }
                Some(Err(e)) => {
                    if is_size_error(&e) {
                        q.push_close(CLOSE_TOO_BIG, "message too big");
                    }
                    break;
                }
                Some(Ok(Message::Text(s))) => {
                    if s.len() > MAX_WS_MESSAGE {
                        q.push_close(CLOSE_TOO_BIG, "message too big");
                        break;
                    }
                    handle(&app, &q, &s).await;
                }
                Some(Ok(Message::Binary(_))) => {
                    q.push_ctrl(&err_msg("bad_request", "binary messages are not accepted"));
                }
                Some(Ok(_)) => {}
            },
            _ = &mut writer => {
                writer_done = true;
                break;
            }
        }
    }
    if !writer_done
        && tokio::time::timeout(Duration::from_secs(2), &mut writer)
            .await
            .is_err()
    {
        writer.abort();
    }
    app.hub.unregister_client(q.id);
}

async fn handle(app: &AppState, q: &Arc<ClientQueue>, text: &str) {
    let hub = &app.hub;
    let msg = match parse_client(text) {
        Ok(m) => m,
        Err(e) => return q.push_ctrl(&err_msg("bad_request", e.to_string())),
    };
    let reply = match msg {
        ClientMsg::Hello { .. } => err_msg("bad_request", "hello already received"),
        ClientMsg::ListSources {} => ServerMsg::Sources {
            items: crate::http::source_list(hub),
        },
        ClientMsg::Open { uri } => {
            let h = hub.clone();
            match tokio::task::spawn_blocking(move || h.open_remote(&uri)).await {
                Ok(Ok(o)) => ServerMsg::Opened {
                    source: o.source,
                    stream_ids: o.stream_ids,
                },
                Ok(Err(e)) => err_msg(e.code(), e.to_string()),
                Err(e) => err_msg("internal", e.to_string()),
            }
        }
        ClientMsg::Configure { stream_id, config } => match hub.configure(stream_id, config) {
            Ok(changed) => ServerMsg::Status {
                state: hub.stream_state(stream_id).unwrap_or(StreamState::Running),
                message: Some(if changed { "configured" } else { "unchanged" }.into()),
                stats: None,
            },
            Err(e) => err_msg(e.code(), e.to_string()),
        },
        ClientMsg::Subscribe {
            stream_ids,
            kinds,
            max_bins,
        } => {
            if let Some(&bad) = stream_ids.iter().find(|s| !hub.has_stream(**s)) {
                err_msg("unknown_stream", format!("unknown stream {bad}"))
            } else if max_bins.is_some_and(|m| m == 0 || m > MAX_FRAME_VALUES) {
                err_msg("bad_request", "max_bins must be in 1..=262144")
            } else {
                let state = stream_ids
                    .first()
                    .and_then(|s| hub.stream_state(*s))
                    .unwrap_or(StreamState::Running);
                q.set_subscription(Subscription {
                    streams: stream_ids.into_iter().collect(),
                    kinds: kinds.into_iter().collect::<HashSet<_>>(),
                    max_bins,
                });
                ServerMsg::Status {
                    state,
                    message: Some("subscribed".into()),
                    stats: None,
                }
            }
        }
        ClientMsg::Pause {} => {
            hub.pause();
            return;
        }
        ClientMsg::Resume {} => {
            hub.resume();
            return;
        }
        ClientMsg::Seek { t_s } => match hub.seek(t_s) {
            Ok(()) => return,
            Err(e) => err_msg(e.code(), e.to_string()),
        },
        ClientMsg::Record {
            stream_id,
            action,
            format,
            max_s,
        } => {
            let h = hub.clone();
            match tokio::task::spawn_blocking(move || {
                crate::http::do_record(&h, stream_id, action, format, max_s)
            })
            .await
            {
                Ok(Ok(recording)) => ServerMsg::Recording { recording },
                Ok(Err(e)) => err_msg(e.code(), e.to_string()),
                Err(e) => err_msg("internal", e.to_string()),
            }
        }
    };
    q.push_ctrl(&reply);
}

/// PowerDb frames are max-hold decimated to `max_bins`; everything else passes through.
pub(crate) fn encode_for(f: &SpectrumFrame, max_bins: Option<u32>) -> Option<Vec<u8>> {
    match max_bins {
        Some(mb) if f.kind == FrameKind::PowerDb && (mb as usize) < f.data.len() => {
            let len = f.data.len();
            let mut d = f.clone();
            d.data = sa_dsp::decimate_max(&f.data, mb as usize);
            d.f_step_hz = f.f_step_hz * len as f64 / d.data.len().max(1) as f64;
            sa_proto::try_encode(&d).ok()
        }
        _ => sa_proto::try_encode(f).ok(),
    }
}

async fn writer(mut sink: SplitSink<WebSocket, Message>, q: Arc<ClientQueue>) {
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let out = loop {
            if q.check_evict() {
                close_now(&mut sink, CLOSE_POLICY, "evicted: client too slow").await;
                return;
            }
            if let Some(o) = q.pop() {
                break o;
            }
            tokio::select! {
                _ = q.notify.notified() => {}
                _ = tick.tick() => {}
            }
        };
        let (msg, last) = match out {
            Out::Text(s) => (Message::Text(s), false),
            Out::Frame(f, mb) => match encode_for(&f, mb) {
                Some(b) => (Message::Binary(b), false),
                None => continue,
            },
            Out::Close(code, reason) => (
                Message::Close(Some(CloseFrame {
                    code,
                    reason: reason.into(),
                })),
                true,
            ),
        };
        let send = sink.send(msg);
        tokio::pin!(send);
        loop {
            tokio::select! {
                r = &mut send => {
                    if r.is_err() {
                        return;
                    }
                    break;
                }
                _ = tick.tick() => {
                    // Stuck in a send to a peer that is not reading: evict without waiting.
                    if q.check_evict() {
                        return;
                    }
                }
            }
        }
        if last {
            return;
        }
    }
}
