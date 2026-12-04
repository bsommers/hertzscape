//! S-04: token, oversize messages, client cap, origin.
mod common;

use std::time::Duration;

use common::*;
use futures_util::SinkExt;
use sa_core::limits::{MAX_CLIENTS, MAX_WS_MESSAGE};
use sa_proto::ServerMsg;
use sa_server::{HubOptions, ServerConfig};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

const TOKEN: &str = "s3cret-token";

async fn token_server() -> sa_server::RunningServer {
    start(
        HubOptions::default(),
        ServerConfig {
            token: Some(TOKEN.into()),
            ..Default::default()
        },
    )
    .await
}

async fn expect_unauthorized(addr: std::net::SocketAddr, token: Option<&str>) {
    let mut ws = connect(addr).await;
    send(&mut ws, &hello_msg(token)).await;
    match recv_ctrl(&mut ws).await {
        ServerMsg::Error { code, .. } => assert_eq!(code, "unauthorized"),
        other => panic!("expected unauthorized, got {other:?}"),
    }
    assert_eq!(recv_close(&mut ws).await, Some(1008));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s04_no_token_or_wrong_token_rejected() {
    let srv = token_server().await;
    expect_unauthorized(srv.addr, None).await;
    expect_unauthorized(srv.addr, Some("wrong")).await;
    expect_unauthorized(srv.addr, Some("s3cret-tokeN")).await;

    // Wrong bearer header → 401 before the upgrade.
    let mut req = url(srv.addr).into_client_request().unwrap();
    req.headers_mut()
        .insert("Authorization", "Bearer nope".parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Err(WsError::Http(resp)) => assert_eq!(resp.status().as_u16(), 401),
        other => panic!("expected 401, got {:?}", other.map(|_| ())),
    }

    // REST requires the bearer token; health does not.
    assert_eq!(http(srv.addr, "GET", "/api/status", &[], "").await.0, 401);
    let bad = [("Authorization", "Bearer wrong")];
    assert_eq!(http(srv.addr, "GET", "/api/status", &bad, "").await.0, 401);
    let good_h = format!("Bearer {TOKEN}");
    let good = [("Authorization", good_h.as_str())];
    assert_eq!(http(srv.addr, "GET", "/api/status", &good, "").await.0, 200);
    assert_eq!(http(srv.addr, "GET", "/healthz", &[], "").await.0, 200);

    // Right token → hello_ok.
    let mut ws = connect(srv.addr).await;
    send(&mut ws, &hello_msg(Some(TOKEN))).await;
    assert!(matches!(
        recv_ctrl(&mut ws).await,
        ServerMsg::HelloOk { .. }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s04_oversize_message_closes_1009() {
    let srv = token_server().await;
    let mut ws = connect(srv.addr).await;
    send(&mut ws, &hello_msg(Some(TOKEN))).await;
    assert!(matches!(
        recv_ctrl(&mut ws).await,
        ServerMsg::HelloOk { .. }
    ));
    let big = "x".repeat(MAX_WS_MESSAGE + 1);
    ws.send(Message::Text(big)).await.unwrap();
    assert_eq!(recv_close(&mut ws).await, Some(1009));

    // Oversize as the very first message, too.
    let mut ws = connect(srv.addr).await;
    ws.send(Message::Text("y".repeat(MAX_WS_MESSAGE + 10)))
        .await
        .unwrap();
    assert_eq!(recv_close(&mut ws).await, Some(1009));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s04_client_cap_503() {
    let srv = start(
        HubOptions::default(),
        ServerConfig {
            hello_timeout: Duration::from_secs(60),
            ..Default::default()
        },
    )
    .await;
    let mut conns = Vec::new();
    for _ in 0..MAX_CLIENTS {
        conns.push(connect(srv.addr).await);
    }
    match tokio_tungstenite::connect_async(url(srv.addr)).await {
        Err(WsError::Http(resp)) => assert_eq!(resp.status().as_u16(), 503),
        other => panic!("33rd client: expected 503, got {:?}", other.map(|_| ())),
    }
    // Freeing a slot admits a new client.
    let mut c = conns.pop().unwrap();
    c.close(None).await.unwrap();
    drop(c);
    let mut ok = false;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if tokio_tungstenite::connect_async(url(srv.addr))
            .await
            .is_ok()
        {
            ok = true;
            break;
        }
    }
    assert!(ok, "slot not released");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s04_cross_origin_ws_refused() {
    let srv = start_default().await;
    let mut req = url(srv.addr).into_client_request().unwrap();
    req.headers_mut()
        .insert("Origin", "http://evil.example".parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Err(WsError::Http(resp)) => assert_eq!(resp.status().as_u16(), 403),
        other => panic!("expected 403, got {:?}", other.map(|_| ())),
    }
    let mut req = url(srv.addr).into_client_request().unwrap();
    let same = format!("http://{}", srv.addr);
    req.headers_mut().insert("Origin", same.parse().unwrap());
    assert!(tokio_tungstenite::connect_async(req).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s04_hello_must_come_first() {
    let srv = start_default().await;
    let mut ws = connect(srv.addr).await;
    send(&mut ws, &sa_proto::ClientMsg::ListSources {}).await;
    assert!(matches!(recv_ctrl(&mut ws).await, ServerMsg::Error { .. }));
    assert_eq!(recv_close(&mut ws).await, Some(1002));
}
