//! S-02: 32 clients, one never reads; the others are unaffected, the slow one is evicted.
mod common;

use std::time::{Duration, Instant};

use common::*;
use futures_util::StreamExt;
use sa_core::AnalyzerConfig;
use sa_core::limits::MAX_CLIENTS;
use sa_server::{HubOptions, ServerConfig};
use tokio::net::TcpSocket;
use tokio_tungstenite::tungstenite::Message;

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn s02_slow_client_dropped_then_evicted() {
    // 1 MS/s, fft 16384 → 60 fps of 32 KiB frames per client (~2 MB/s each).
    let srv = start(
        HubOptions {
            default_config: AnalyzerConfig {
                fft_size: 16384,
                overlap: 0.5,
                output_rate_hz: 60.0,
                peaks: 0,
                ..AnalyzerConfig::default()
            },
            ..HubOptions::default()
        },
        ServerConfig::default(),
    )
    .await;
    let addr = srv.addr;
    let mut ctl = connect_hello(addr).await;
    let ids = open(&mut ctl, "gen:sine?f=1000&fs=1000000").await;
    subscribe(&mut ctl, ids.clone(), None).await;

    // The slow client: tiny receive buffer, subscribes, then never reads again.
    let sock = TcpSocket::new_v4().unwrap();
    sock.set_recv_buffer_size(4096).unwrap();
    let tcp = sock.connect(addr).await.unwrap();
    let (mut slow, _) =
        tokio_tungstenite::client_async(url(addr), tokio_tungstenite::MaybeTlsStream::Plain(tcp))
            .await
            .unwrap();
    send(&mut slow, &hello_msg(None)).await;
    let _ = recv_ctrl(&mut slow).await;
    subscribe(&mut slow, ids.clone(), None).await;
    let slow_id = srv.hub.clients().iter().map(|c| c.id).max().unwrap();

    // 30 more reading clients (32 total with `ctl` and `slow`).
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut tasks = Vec::new();
    for _ in 0..MAX_CLIENTS - 2 {
        let mut ws = connect_hello(addr).await;
        subscribe(&mut ws, ids.clone(), None).await;
        tasks.push(reader(ws, stop.clone()));
    }
    tasks.push(reader(ctl, stop.clone()));
    assert_eq!(srv.hub.clients().len(), MAX_CLIENTS);

    // Watch the slow client: it must drop (counted) and then be evicted ~5 s later.
    let t0 = Instant::now();
    let mut first_drop: Option<Instant> = None;
    let mut max_dropped = 0;
    let evicted_at = loop {
        assert!(
            t0.elapsed() < Duration::from_secs(16),
            "slow client never evicted"
        );
        if srv.hub.evicted_total() >= 1 {
            break Instant::now();
        }
        if let Some(c) = srv.hub.clients().into_iter().find(|c| c.id == slow_id) {
            if c.dropped > 0 && first_drop.is_none() {
                first_drop = Some(Instant::now());
            }
            max_dropped = max_dropped.max(c.dropped);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let first_drop = first_drop.expect("slow client dropped frames before eviction");
    assert!(max_dropped > 0);
    let to_evict = evicted_at - first_drop;
    assert!(
        to_evict >= Duration::from_millis(4500) && to_evict <= Duration::from_millis(7000),
        "evicted {to_evict:?} after first drop"
    );
    assert_eq!(
        srv.hub.evicted_total(),
        1,
        "only the slow client is evicted"
    );

    // Nobody else dropped anything while the slow client was stalled.
    // The connection task unregisters the evicted client right after the writer stops.
    let mut others = srv.hub.clients();
    for _ in 0..40 {
        if others.iter().all(|c| c.id != slow_id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        others = srv.hub.clients();
    }
    assert_eq!(
        others.len(),
        MAX_CLIENTS - 1,
        "slow client gone, others connected"
    );
    for c in &others {
        assert_eq!(c.dropped, 0, "reading client {} dropped frames", c.id);
    }
    // Everyone else received ~60 fps over a 4 s window.
    while t0.elapsed() < Duration::from_secs(6) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    for t in tasks {
        let (n, _ws) = t.await.unwrap();
        assert!(n >= 200, "reading client got {n} frames in 4 s (want ~240)");
    }
    assert!(srv.hub.clients().iter().all(|c| c.id != slow_id));
}

fn reader(
    mut ws: Ws,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> tokio::task::JoinHandle<(u32, Ws)> {
    tokio::spawn(async move {
        // Keep reading until told to stop; count frames received between t=2 s and t=6 s.
        let t0 = Instant::now();
        let mut n = 0u32;
        while !stop.load(std::sync::atomic::Ordering::SeqCst) {
            match tokio::time::timeout(Duration::from_millis(200), ws.next()).await {
                Ok(Some(Ok(Message::Binary(_))))
                    if (2.0..6.0).contains(&t0.elapsed().as_secs_f64()) =>
                {
                    n += 1
                }
                Ok(Some(Ok(_))) | Err(_) => {}
                _ => break,
            }
        }
        (n, ws)
    })
}
