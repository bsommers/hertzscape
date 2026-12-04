//! Shared helpers for sa-server integration tests.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use sa_core::AnalyzerConfig;
use sa_proto::{ClientKind, ClientMsg, ServerMsg};
use sa_server::{Hub, HubOptions, RunningServer, ServerConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// fft 1024 / 50 % overlap at 48 kHz → 93.75 FFTs/s, so the 60 fps cap is what limits.
pub fn fast_config() -> AnalyzerConfig {
    AnalyzerConfig {
        fft_size: 1024,
        overlap: 0.5,
        output_rate_hz: 60.0,
        ..AnalyzerConfig::default()
    }
}

pub async fn start(opts: HubOptions, mut cfg: ServerConfig) -> RunningServer {
    cfg.bind = "127.0.0.1:0".parse().unwrap();
    sa_server::start(cfg, Hub::new(opts))
        .await
        .expect("server starts")
}

pub async fn start_default() -> RunningServer {
    start(
        HubOptions {
            default_config: fast_config(),
            ..HubOptions::default()
        },
        ServerConfig::default(),
    )
    .await
}

pub fn url(addr: SocketAddr) -> String {
    format!("ws://{addr}/ws")
}

pub async fn connect(addr: SocketAddr) -> Ws {
    tokio_tungstenite::connect_async(url(addr))
        .await
        .expect("ws connect")
        .0
}

pub async fn send(ws: &mut Ws, m: &ClientMsg) {
    ws.send(Message::Text(serde_json::to_string(m).unwrap()))
        .await
        .expect("send");
}

pub fn hello_msg(token: Option<&str>) -> ClientMsg {
    ClientMsg::Hello {
        token: token.map(str::to_string),
        client: ClientKind::Cli,
        version: "1".into(),
    }
}

/// Next control message (binary frames are skipped). Panics on timeout or close.
pub async fn recv_ctrl(ws: &mut Ws) -> ServerMsg {
    let fut = async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(s))) => {
                    return serde_json::from_str::<ServerMsg>(&s).unwrap();
                }
                Some(Ok(Message::Binary(_)))
                | Some(Ok(Message::Ping(_)))
                | Some(Ok(Message::Pong(_))) => {}
                other => panic!("expected control message, got {other:?}"),
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), fut)
        .await
        .expect("control message within 10 s")
}

/// Hello and wait for hello_ok.
pub async fn connect_hello(addr: SocketAddr) -> Ws {
    let mut ws = connect(addr).await;
    send(&mut ws, &hello_msg(None)).await;
    assert!(matches!(
        recv_ctrl(&mut ws).await,
        ServerMsg::HelloOk { .. }
    ));
    ws
}

/// Next close code (other messages skipped); `None` if the stream ends without a close frame.
pub async fn recv_close(ws: &mut Ws) -> Option<u16> {
    let fut = async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Close(c))) => return c.map(|c| u16::from(c.code)),
                Some(Ok(_)) => {}
                Some(Err(_)) | None => return None,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), fut)
        .await
        .expect("close within 10 s")
}

/// Minimal HTTP/1.1 request; returns (status, body).
pub async fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    if !body.is_empty() {
        req.push_str("Content-Type: application/json\r\n");
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut out))
        .await
        .expect("http response within 10 s")
        .unwrap();
    let text = String::from_utf8_lossy(&out).to_string();
    let status: u16 = text
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let body = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        dechunk(body)
    } else {
        body.to_string()
    };
    (status, body)
}

fn dechunk(mut b: &str) -> String {
    let mut out = String::new();
    while let Some((len, rest)) = b.split_once("\r\n") {
        let Ok(n) = usize::from_str_radix(len.trim(), 16) else {
            break;
        };
        if n == 0 || rest.len() < n {
            break;
        }
        out.push_str(&rest[..n]);
        b = rest[n..].trim_start_matches("\r\n");
    }
    out
}

/// Opens `uri` over WS and returns its stream ids.
pub async fn open(ws: &mut Ws, uri: &str) -> Vec<u16> {
    send(ws, &ClientMsg::Open { uri: uri.into() }).await;
    match recv_ctrl(ws).await {
        ServerMsg::Opened { stream_ids, .. } => stream_ids,
        other => panic!("expected opened, got {other:?}"),
    }
}

pub async fn subscribe(ws: &mut Ws, streams: Vec<u16>, max_bins: Option<u32>) {
    send(
        ws,
        &ClientMsg::Subscribe {
            stream_ids: streams,
            kinds: vec![sa_core::FrameKind::PowerDb],
            max_bins,
        },
    )
    .await;
    match recv_ctrl(ws).await {
        ServerMsg::Status { message, .. } => assert_eq!(message.as_deref(), Some("subscribed")),
        other => panic!("expected subscribed status, got {other:?}"),
    }
}

/// Collects binary frames for `dur` (decoded). Control messages are ignored.
pub async fn collect_frames(ws: &mut Ws, dur: Duration) -> Vec<sa_core::SpectrumFrame> {
    let mut v = Vec::new();
    let end = tokio::time::Instant::now() + dur;
    while let Ok(m) = tokio::time::timeout_at(end, ws.next()).await {
        match m {
            Some(Ok(Message::Binary(b))) => v.push(sa_proto::decode(&b).expect("valid GLF1")),
            Some(Ok(_)) => {}
            _ => break,
        }
    }
    v
}
