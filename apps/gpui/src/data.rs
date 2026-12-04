//! Data path: a background producer (local sa-ingest + sa-dsp thread, or a WebSocket client
//! on its own tokio runtime) feeding `Event`s to the UI through a bounded channel.
//! Frames are dropped (and counted) when the UI falls behind; control events are not.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use sa_core::limits::MAX_WS_MESSAGE;
use sa_core::{AnalyzerConfig, BandSpec, FrameKind, SourceInfo, SpectrumFrame};
use sa_dsp::Analyzer;
use sa_proto::{ClientKind, ClientMsg, ServerMsg, StreamState};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// Frames buffered between producer and UI before new frames are dropped.
pub const EVENT_QUEUE: usize = 1024;
/// Display decimation requested from the server.
pub const MAX_BINS: u32 = 4096;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Opened(SourceInfo),
    Frame(SpectrumFrame),
    Status {
        state: StreamState,
        message: Option<String>,
    },
    Error(String),
    Eof,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Configure(AnalyzerConfig),
    Pause,
    Resume,
    Seek(f64),
    Open(String),
    Shutdown,
}

#[derive(Debug, Default)]
pub struct Counters {
    /// Frames handed to the UI queue.
    pub sent: AtomicU64,
    /// Frames dropped because the UI queue was full.
    pub dropped: AtomicU64,
    /// Undecodable WebSocket binary messages.
    pub bad_frames: AtomicU64,
}

/// Producer-side handle.
#[derive(Clone)]
pub struct Emitter {
    tx: SyncSender<Event>,
    counters: Arc<Counters>,
    /// Block instead of dropping when the UI queue is full (headless check).
    lossless: bool,
}

impl Emitter {
    /// Returns false once the UI side is gone.
    pub fn frame(&self, f: SpectrumFrame) -> bool {
        if self.lossless {
            let ok = self.tx.send(Event::Frame(f)).is_ok();
            if ok {
                self.counters.sent.fetch_add(1, Ordering::Relaxed);
            }
            return ok;
        }
        match self.tx.try_send(Event::Frame(f)) {
            Ok(()) => {
                self.counters.sent.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Full(_)) => {
                self.counters.dropped.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    pub fn event(&self, e: Event) -> bool {
        self.tx.send(e).is_ok()
    }
}

/// UI-side handle to a running producer.
pub struct DataLink {
    pub rx: Receiver<Event>,
    pub cmd: UnboundedSender<Cmd>,
    pub counters: Arc<Counters>,
    pub label: String,
    pub remote: bool,
    thread: Option<JoinHandle<()>>,
}

impl DataLink {
    pub fn send(&self, c: Cmd) {
        let _ = self.cmd.send(c);
    }

    /// Drain everything queued right now (bounded by the queue size).
    pub fn drain(&self) -> Vec<Event> {
        self.rx.try_iter().take(EVENT_QUEUE * 2).collect()
    }
}

impl Drop for DataLink {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Shutdown);
        if let Some(t) = self.thread.take() {
            // Do not hang the UI on exit: the producer polls its command queue often.
            let deadline = Instant::now() + Duration::from_millis(500);
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

fn channel() -> (Emitter, Receiver<Event>, Arc<Counters>) {
    let (tx, rx) = mpsc::sync_channel(EVENT_QUEUE);
    let counters = Arc::new(Counters::default());
    (
        Emitter {
            tx,
            counters: counters.clone(),
            lossless: false,
        },
        rx,
        counters,
    )
}

/// Analyzer config for the GPUI views: bands for the strip, time samples for the scope,
/// IQ points for the constellation.
pub fn view_config(base: &AnalyzerConfig, info: &SourceInfo) -> AnalyzerConfig {
    let mut c = base.clone();
    c.emit_time = true;
    c.emit_iq = info.complex;
    if c.bands.is_none() {
        c.bands = Some(if info.complex {
            BandSpec::Linear { count: 64 }
        } else {
            BandSpec::ThirdOctave
        });
    }
    c
}

// ---------------------------------------------------------------------------------------
// Local mode

/// Real-time pacing on the source clock (same policy as the server hub).
struct Pacer {
    fs: f64,
    origin: Option<(Instant, u64)>,
}

impl Pacer {
    fn wait(&mut self, n: u64) {
        let (start, done) = self.origin.get_or_insert((Instant::now(), 0));
        *done += n;
        let target = *start + Duration::from_secs_f64(*done as f64 / self.fs);
        let now = Instant::now();
        if now > target + Duration::from_millis(500) {
            self.origin = Some((now, 0));
            return;
        }
        if target > now {
            std::thread::sleep(target - now);
        }
    }
}

/// Open `uri` and start the local producer, paced to the source clock and dropping frames
/// when the UI falls behind. Errors opening the source or building the analyzer are
/// returned here.
pub fn spawn_local(uri: &str, base: AnalyzerConfig, paced: bool) -> Result<DataLink, String> {
    spawn_local_with(uri, base, paced, false)
}

/// `paced = false, lossless = true` runs as fast as the consumer (headless check).
pub fn spawn_local_with(
    uri: &str,
    base: AnalyzerConfig,
    paced: bool,
    lossless: bool,
) -> Result<DataLink, String> {
    let src = sa_ingest::open_source(uri).map_err(|e| format!("{uri}: {e}"))?;
    let info = src.info().clone();
    let cfg = view_config(&base, &info);
    let an = Analyzer::new(cfg.clone(), &info).map_err(|e| e.to_string())?;
    let (mut em, rx, counters) = channel();
    em.lossless = lossless;
    let (cmd, cmd_rx) = unbounded_channel();
    let thread = std::thread::Builder::new()
        .name("hertzscape-local".into())
        .spawn(move || local_loop(src, an, cfg, em, cmd_rx, paced))
        .map_err(|e| e.to_string())?;
    Ok(DataLink {
        rx,
        cmd,
        counters,
        label: uri.to_string(),
        remote: false,
        thread: Some(thread),
    })
}

fn block_len(info: &SourceInfo) -> usize {
    ((info.sample_rate / 240.0) as usize).clamp(64, 65_536)
}

fn local_loop(
    mut src: Box<dyn sa_core::Source>,
    mut an: Analyzer,
    mut cfg: AnalyzerConfig,
    em: Emitter,
    mut cmd_rx: UnboundedReceiver<Cmd>,
    paced: bool,
) {
    let mut info = src.info().clone();
    if !em.event(Event::Opened(info.clone())) {
        return;
    }
    let new_pacer = |info: &SourceInfo| Pacer {
        fs: info.sample_rate.max(1.0),
        origin: None,
    };
    let mut pacer = new_pacer(&info);
    let mut paused = false;
    loop {
        loop {
            match cmd_rx.try_recv() {
                Ok(Cmd::Shutdown) | Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    return;
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                Ok(Cmd::Configure(c)) => {
                    let c = view_config(&c, &info);
                    match an.reconfigure(c.clone()) {
                        Ok(()) => cfg = c,
                        Err(e) => {
                            em.event(Event::Error(format!("configure: {e}")));
                        }
                    }
                }
                Ok(Cmd::Pause) => {
                    paused = true;
                    em.event(Event::Status {
                        state: StreamState::Paused,
                        message: None,
                    });
                }
                Ok(Cmd::Resume) => {
                    paused = false;
                    pacer.origin = None;
                    em.event(Event::Status {
                        state: StreamState::Running,
                        message: None,
                    });
                }
                Ok(Cmd::Seek(t)) => match src.seek(t.max(0.0)) {
                    Ok(()) => pacer.origin = None,
                    Err(e) => {
                        em.event(Event::Error(format!("seek: {e}")));
                    }
                },
                Ok(Cmd::Open(uri)) => {
                    let opened = sa_ingest::open_source(&uri)
                        .map_err(|e| format!("{uri}: {e}"))
                        .and_then(|s| {
                            let i = s.info().clone();
                            let c = view_config(&cfg, &i);
                            let a = Analyzer::new(c.clone(), &i).map_err(|e| e.to_string())?;
                            Ok((s, i, a, c))
                        });
                    match opened {
                        Ok((s, i, a, c)) => {
                            src = s;
                            info = i;
                            an = a;
                            cfg = c;
                            pacer = new_pacer(&info);
                            paused = false;
                            em.event(Event::Opened(info.clone()));
                        }
                        Err(e) => {
                            em.event(Event::Error(e));
                        }
                    }
                }
            }
        }
        if paused {
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        match src.read(block_len(&info)) {
            Ok(Some(block)) => {
                let n = block.samples.frames() as u64;
                for f in an.push(&block) {
                    if !em.frame(f) {
                        return;
                    }
                }
                if paced && !info_is_live(&info) {
                    pacer.wait(n);
                }
            }
            Ok(None) => {
                paused = true;
                if !em.event(Event::Eof) {
                    return;
                }
            }
            Err(sa_core::SourceError::Timeout) => {}
            Err(e) => {
                paused = true;
                if !em.event(Event::Error(e.to_string())) {
                    return;
                }
            }
        }
    }
}

/// Live sources pace themselves (they block in `read`).
fn info_is_live(info: &SourceInfo) -> bool {
    use sa_core::SourceKind::*;
    matches!(info.kind, Audio | Stdin | Tcp | RtlTcp | Soapy | WebSocket)
}

// ---------------------------------------------------------------------------------------
// Remote mode

/// Connect to a `hertzscape serve` WebSocket (`ws://host:port/ws`) on a background thread.
pub fn spawn_ws(url: &str, token: Option<String>) -> DataLink {
    let (em, rx, counters) = channel();
    let (cmd, cmd_rx) = unbounded_channel();
    let url_s = url.to_string();
    let c2 = counters.clone();
    let thread = std::thread::Builder::new()
        .name("hertzscape-ws".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    em.event(Event::Error(format!("tokio: {e}")));
                    return;
                }
            };
            rt.block_on(async move {
                if let Err(e) = ws_session(&url_s, token, &em, cmd_rx, &c2).await {
                    em.event(Event::Error(e));
                }
            });
        })
        .ok();
    DataLink {
        rx,
        cmd,
        counters,
        label: url.to_string(),
        remote: true,
        thread,
    }
}

pub fn ws_config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(MAX_WS_MESSAGE),
        max_frame_size: Some(MAX_WS_MESSAGE),
        ..Default::default()
    }
}

fn json(m: &ClientMsg) -> Message {
    Message::Text(serde_json::to_string(m).expect("control messages serialize"))
}

pub const SUBSCRIBE_KINDS: [FrameKind; 5] = [
    FrameKind::PowerDb,
    FrameKind::BandsDb,
    FrameKind::Peaks,
    FrameKind::TimeSamples,
    FrameKind::IqPoints,
];

fn cmd_msg(c: Cmd) -> Option<ClientMsg> {
    Some(match c {
        Cmd::Configure(config) => ClientMsg::Configure {
            stream_id: 0,
            config,
        },
        Cmd::Pause => ClientMsg::Pause {},
        Cmd::Resume => ClientMsg::Resume {},
        Cmd::Seek(t_s) => ClientMsg::Seek { t_s },
        Cmd::Open(uri) => ClientMsg::Open { uri },
        Cmd::Shutdown => return None,
    })
}

async fn ws_session(
    url: &str,
    token: Option<String>,
    em: &Emitter,
    mut cmd_rx: UnboundedReceiver<Cmd>,
    counters: &Counters,
) -> Result<(), String> {
    let req = url
        .into_client_request()
        .map_err(|e| format!("{url}: {e}"))?;
    let (ws, _) = tokio::time::timeout(
        CONNECT_TIMEOUT,
        tokio_tungstenite::connect_async_with_config(req, Some(ws_config()), true),
    )
    .await
    .map_err(|_| format!("{url}: connect timed out"))?
    .map_err(|e| format!("{url}: {e}"))?;
    let (mut sink, mut stream) = ws.split();
    let send = |m: ClientMsg| json(&m);
    sink.send(send(ClientMsg::Hello {
        token,
        client: ClientKind::Gpui,
        version: "1".into(),
    }))
    .await
    .map_err(|e| e.to_string())?;

    // Hello phase.
    let first = tokio::time::timeout(CONNECT_TIMEOUT, stream.next())
        .await
        .map_err(|_| "no hello reply".to_string())?;
    match first {
        Some(Ok(Message::Text(t))) => match serde_json::from_str::<ServerMsg>(&t) {
            Ok(ServerMsg::HelloOk { .. }) => {}
            Ok(ServerMsg::Error { code, message }) => return Err(format!("{code}: {message}")),
            Ok(other) => return Err(format!("unexpected first message {other:?}")),
            Err(e) => return Err(format!("bad hello reply: {e}")),
        },
        Some(Ok(other)) => return Err(format!("unexpected first message {other:?}")),
        Some(Err(e)) => return Err(e.to_string()),
        None => return Err("server closed during hello".into()),
    }
    sink.send(send(ClientMsg::Subscribe {
        stream_ids: vec![0],
        kinds: SUBSCRIBE_KINDS.to_vec(),
        max_bins: Some(MAX_BINS),
    }))
    .await
    .map_err(|e| e.to_string())?;
    em.event(Event::Status {
        state: StreamState::Running,
        message: Some("connected".into()),
    });

    loop {
        tokio::select! {
            m = stream.next() => match m {
                None | Some(Ok(Message::Close(_))) => {
                    em.event(Event::Error("server closed the connection".into()));
                    return Ok(());
                }
                Some(Err(e)) => return Err(e.to_string()),
                Some(Ok(Message::Binary(b))) => match sa_proto::decode(&b) {
                    Ok(f) => {
                        if !em.frame(f) {
                            return Ok(());
                        }
                    }
                    Err(e) => {
                        if counters.bad_frames.fetch_add(1, Ordering::Relaxed) == 0 {
                            em.event(Event::Error(format!("bad frame: {e:?}")));
                        }
                    }
                },
                Some(Ok(Message::Text(t))) => {
                    let ev = match serde_json::from_str::<ServerMsg>(&t) {
                        Ok(ServerMsg::Status { state, message, .. }) => Some(Event::Status { state, message }),
                        Ok(ServerMsg::Error { code, message }) => Some(Event::Error(format!("{code}: {message}"))),
                        Ok(ServerMsg::Opened { source, .. }) => Some(Event::Opened(source)),
                        Ok(_) => None,
                        Err(e) => Some(Event::Error(format!("bad control message: {e}"))),
                    };
                    if let Some(ev) = ev && !em.event(ev) {
                        return Ok(());
                    }
                }
                Some(Ok(_)) => {}
            },
            c = cmd_rx.recv() => match c.and_then(cmd_msg) {
                Some(m) => sink.send(json(&m)).await.map_err(|e| e.to_string())?,
                None => {
                    let _ = sink.send(Message::Close(None)).await;
                    return Ok(());
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_core::FrameKind;
    use tokio::net::TcpListener;

    fn frame(seq: u64, kind: FrameKind) -> SpectrumFrame {
        SpectrumFrame {
            seq,
            t_ns: seq * 1000,
            stream_id: 0,
            kind,
            f_start_hz: 0.0,
            f_step_hz: 10.0,
            data: vec![-60.0, -20.0, -80.0, -90.0],
            complex_source: false,
            fftshifted: false,
            band_edges_hz: None,
            overload: false,
        }
    }

    fn recv(link: &DataLink, timeout: Duration) -> Option<Event> {
        link.rx.recv_timeout(timeout).ok()
    }

    /// In-test WS server speaking the control protocol: checks hello + token and subscribe,
    /// then sends three frames, one garbage binary message and a status, then waits for
    /// `pause` and closes.
    async fn fake_server(l: TcpListener, token: &'static str) -> Vec<ClientMsg> {
        let (tcp, _) = l.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let mut got = Vec::new();
        let read = |m: Message| match m {
            Message::Text(t) => sa_proto::parse_client(&t).unwrap(),
            other => panic!("unexpected {other:?}"),
        };
        let hello = read(ws.next().await.unwrap().unwrap());
        match &hello {
            ClientMsg::Hello {
                token: t, client, ..
            } => {
                assert_eq!(*client, ClientKind::Gpui);
                if t.as_deref() != Some(token) {
                    let e = ServerMsg::Error {
                        code: "unauthorized".into(),
                        message: "bad token".into(),
                    };
                    ws.send(Message::Text(serde_json::to_string(&e).unwrap()))
                        .await
                        .unwrap();
                    return vec![hello];
                }
            }
            other => panic!("expected hello, got {other:?}"),
        }
        got.push(hello);
        let ok = ServerMsg::HelloOk {
            server_version: "test".into(),
        };
        ws.send(Message::Text(serde_json::to_string(&ok).unwrap()))
            .await
            .unwrap();
        got.push(read(ws.next().await.unwrap().unwrap()));
        for s in 0..3 {
            ws.send(Message::Binary(sa_proto::encode(&frame(
                s,
                FrameKind::PowerDb,
            ))))
            .await
            .unwrap();
        }
        ws.send(Message::Binary(b"GLF1 garbage".to_vec()))
            .await
            .unwrap();
        let st = ServerMsg::Status {
            state: StreamState::Running,
            message: Some("hi".into()),
            stats: None,
        };
        ws.send(Message::Text(serde_json::to_string(&st).unwrap()))
            .await
            .unwrap();
        // Wait for the client's pause, then close.
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Text(t) = m {
                let m = sa_proto::parse_client(&t).unwrap();
                let done = m == ClientMsg::Pause {};
                got.push(m);
                if done {
                    break;
                }
            }
        }
        let _ = ws.close(None).await;
        got
    }

    fn server(token: &'static str) -> (String, std::thread::JoinHandle<Vec<ClientMsg>>) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let l = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("ws://{}/ws", l.local_addr().unwrap());
        let h = std::thread::spawn(move || rt.block_on(fake_server(l, token)));
        (url, h)
    }

    #[test]
    fn g01_ws_handshake_frames_and_commands() {
        let (url, h) = server("sekrit");
        let link = spawn_ws(&url, Some("sekrit".into()));
        let t = Duration::from_secs(5);
        assert!(matches!(
            recv(&link, t),
            Some(Event::Status { message: Some(m), .. }) if m == "connected"
        ));
        let mut seqs = Vec::new();
        let mut saw_bad = false;
        let mut saw_status = false;
        while !(seqs.len() == 3 && saw_bad && saw_status) {
            match recv(&link, t).expect("event") {
                Event::Frame(f) => {
                    assert_eq!(f.kind, FrameKind::PowerDb);
                    assert_eq!(f.data.len(), 4);
                    seqs.push(f.seq);
                }
                Event::Error(e) => {
                    assert!(e.starts_with("bad frame"), "{e}");
                    saw_bad = true;
                }
                Event::Status { message, .. } => {
                    assert_eq!(message.as_deref(), Some("hi"));
                    saw_status = true;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(seqs, vec![0, 1, 2]);
        assert_eq!(link.counters.bad_frames.load(Ordering::Relaxed), 1);
        link.send(Cmd::Configure(AnalyzerConfig::default()));
        link.send(Cmd::Pause);
        let got = h.join().unwrap();
        assert!(matches!(
            &got[1],
            ClientMsg::Subscribe { stream_ids, kinds, max_bins: Some(MAX_BINS) }
                if stream_ids == &[0] && kinds.len() == 5
        ));
        assert!(matches!(&got[2], ClientMsg::Configure { stream_id: 0, .. }));
        assert_eq!(got[3], ClientMsg::Pause {});
        // Server closed: the link reports it.
        let mut closed = false;
        while let Some(ev) = recv(&link, t) {
            if let Event::Error(e) = ev {
                closed |= e.contains("closed") || e.contains("reset") || e.contains("Connection");
                break;
            }
        }
        assert!(closed);
    }

    #[test]
    fn g01_ws_bad_token_is_reported() {
        let (url, h) = server("right");
        let link = spawn_ws(&url, Some("wrong".into()));
        match recv(&link, Duration::from_secs(5)) {
            Some(Event::Error(e)) => assert!(e.contains("unauthorized"), "{e}"),
            other => panic!("expected error, got {other:?}"),
        }
        h.join().unwrap();
    }

    #[test]
    fn g01_ws_unreachable_is_reported() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        drop(l);
        let link = spawn_ws(&format!("ws://{addr}/ws"), None);
        assert!(matches!(
            recv(&link, Duration::from_secs(12)),
            Some(Event::Error(_))
        ));
    }

    #[test]
    fn g01_queue_full_drops_frames_and_counts() {
        let (em, rx, counters) = channel();
        for s in 0..(EVENT_QUEUE as u64 + 10) {
            assert!(em.frame(frame(s, FrameKind::PowerDb)));
        }
        assert_eq!(counters.dropped.load(Ordering::Relaxed), 10);
        assert_eq!(counters.sent.load(Ordering::Relaxed), EVENT_QUEUE as u64);
        drop(rx);
        assert!(!em.frame(frame(0, FrameKind::PowerDb)));
    }

    #[test]
    fn g01_local_link_produces_frames_and_obeys_commands() {
        let link =
            spawn_local("gen:sine?f=1000&fs=48000", AnalyzerConfig::default(), false).unwrap();
        let t = Duration::from_secs(5);
        assert!(matches!(recv(&link, t), Some(Event::Opened(i)) if i.sample_rate == 48000.0));
        let mut kinds = std::collections::HashSet::new();
        while kinds.len() < 4 {
            if let Some(Event::Frame(f)) = recv(&link, t) {
                kinds.insert(f.kind);
            }
        }
        assert!(kinds.contains(&FrameKind::BandsDb) && kinds.contains(&FrameKind::TimeSamples));
        link.send(Cmd::Pause);
        let mut paused = false;
        for _ in 0..(EVENT_QUEUE * 4) {
            match recv(&link, t) {
                Some(Event::Status {
                    state: StreamState::Paused,
                    ..
                }) => {
                    paused = true;
                    break;
                }
                Some(_) => {}
                None => break,
            }
        }
        assert!(paused);
        assert!(spawn_local("bogus:thing", AnalyzerConfig::default(), true).is_err());
    }

    #[test]
    fn g01_view_config_enables_view_kinds() {
        let mut info = sa_ingest::list_sources().remove(0);
        info.complex = true;
        let c = view_config(&AnalyzerConfig::default(), &info);
        assert!(c.emit_iq && c.emit_time);
        assert_eq!(c.bands, Some(BandSpec::Linear { count: 64 }));
        info.complex = false;
        let c = view_config(&AnalyzerConfig::default(), &info);
        assert!(!c.emit_iq);
        assert_eq!(c.bands, Some(BandSpec::ThirdOctave));
        assert!(c.validate().is_ok());
    }
}
