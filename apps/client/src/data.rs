//! Data path: one stream of [`DataEvent`]s per session, from either a WebSocket server
//! (`--connect`) or a local source analyzed on a worker thread (`--source`). The GUI wraps the
//! stream in an iced `Subscription`; the headless check polls the same stream directly.

use futures::channel::mpsc;
use futures::{SinkExt, Stream, StreamExt};
use sa_core::{AnalyzerConfig, BandSpec, FrameKind, SourceInfo, SpectrumFrame};
use sa_proto::{ClientKind, ClientMsg, ServerMsg, StreamState};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Bins requested from the server per frame (it max-hold decimates).
pub const WS_MAX_BINS: u32 = 4096;
/// Frames buffered between the local worker and the UI before dropping.
pub const LOCAL_QUEUE: usize = 256;
const BACKOFF_MIN: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(8);

/// Requests from the UI to the data session.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Open(String),
    Configure(AnalyzerConfig),
    Pause,
    Resume,
    Seek(f64),
}

pub type CommandTx = mpsc::UnboundedSender<Command>;

#[derive(Clone, Debug)]
pub enum DataEvent {
    /// The session is up; send commands here.
    Ready(CommandTx),
    /// Transport connected (WebSocket) — text is the peer description.
    Connected(String),
    /// A source was opened; its frames arrive on `stream_ids` (first = primary).
    Opened(SourceInfo, Vec<u16>),
    Frame(Arc<SpectrumFrame>),
    /// Frames lost before reaching the UI.
    Dropped(u64),
    /// Human-readable state for the status bar.
    Status(String),
    /// Server reported an error (the session continues).
    Error(String),
    /// Transport lost; `retry_in` is the backoff before the next attempt.
    Disconnected {
        reason: String,
        retry_in: Duration,
    },
    /// Source reached its end.
    Eof,
}

/// Session parameters (hashable: the iced subscription is keyed by it).
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum SessionCfg {
    Ws {
        url: String,
        token: Option<String>,
        /// Ask the server to open this source after `hello`.
        source: Option<String>,
    },
    Local {
        uri: String,
        /// Pace reads to the source sample rate (off for the headless check).
        realtime: bool,
    },
}

/// Analyzer config used by this client (local mode, and sent to the server on `configure`).
pub fn default_config() -> AnalyzerConfig {
    AnalyzerConfig {
        bands: Some(bands_for(false)),
        emit_iq: true,
        ..AnalyzerConfig::default()
    }
}

/// Band plan for the strip view: third-octave for real (audio) sources, linear for IQ
/// (whose span is centered on the tuner frequency and includes negative offsets).
pub fn bands_for(complex: bool) -> BandSpec {
    if complex {
        BandSpec::Linear { count: 64 }
    } else {
        BandSpec::ThirdOctave
    }
}

pub fn session(cfg: &SessionCfg) -> futures::stream::BoxStream<'static, DataEvent> {
    match cfg.clone() {
        SessionCfg::Ws { url, token, source } => ws_stream(url, token, source).boxed(),
        SessionCfg::Local { uri, realtime } => local_stream(uri, realtime).boxed(),
    }
}

// ---------------------------------------------------------------------------------------------
// Local mode

pub fn local_stream(uri: String, realtime: bool) -> impl Stream<Item = DataEvent> {
    let (tx, rx) = mpsc::channel(LOCAL_QUEUE);
    let (ctx, crx) = mpsc::unbounded();
    let spawned = std::thread::Builder::new()
        .name("local-source".into())
        .spawn(move || LocalWorker::new(tx, crx, realtime).run(uri));
    let first = match spawned {
        Ok(_) => DataEvent::Ready(ctx),
        Err(e) => DataEvent::Error(format!("worker thread: {e}")),
    };
    futures::stream::once(async move { first }).chain(rx)
}

struct LocalWorker {
    tx: mpsc::Sender<DataEvent>,
    crx: mpsc::UnboundedReceiver<Command>,
    realtime: bool,
    pending_drops: u64,
    cfg: AnalyzerConfig,
}

impl LocalWorker {
    fn new(
        tx: mpsc::Sender<DataEvent>,
        crx: mpsc::UnboundedReceiver<Command>,
        realtime: bool,
    ) -> Self {
        Self {
            tx,
            crx,
            realtime,
            pending_drops: 0,
            cfg: default_config(),
        }
    }

    /// Send, counting a drop when the UI is behind. Returns false once the UI is gone.
    fn send(&mut self, ev: DataEvent, droppable: bool) -> bool {
        if self.pending_drops > 0
            && self
                .tx
                .try_send(DataEvent::Dropped(self.pending_drops))
                .is_ok()
        {
            self.pending_drops = 0;
        }
        match self.tx.try_send(ev) {
            Ok(()) => true,
            Err(e) if e.is_disconnected() => false,
            Err(e) => {
                if droppable {
                    self.pending_drops += 1;
                    true
                } else {
                    // Control events must arrive: wait for room.
                    futures::executor::block_on(self.tx.send(e.into_inner())).is_ok()
                }
            }
        }
    }

    fn open(&mut self, uri: &str) -> Option<(Box<dyn sa_core::Source>, sa_dsp::Analyzer)> {
        let src = match sa_ingest::open_source(uri) {
            Ok(s) => s,
            Err(e) => {
                self.send(DataEvent::Error(format!("open {uri}: {e}")), false);
                return None;
            }
        };
        self.cfg.bands = Some(bands_for(src.info().complex));
        let an = match sa_dsp::Analyzer::new(self.cfg.clone(), src.info()) {
            Ok(a) => a,
            Err(e) => {
                self.send(DataEvent::Error(format!("analyzer: {e}")), false);
                return None;
            }
        };
        self.send(DataEvent::Opened(src.info().clone(), vec![0]), false);
        self.send(DataEvent::Status(format!("local {uri}")), false);
        Some((src, an))
    }

    fn run(mut self, uri: String) {
        let mut cur = self.open(&uri);
        let mut paused = false;
        let mut eof = false;
        let mut clock: Option<(Instant, f64)> = None; // (start, samples read since start)
        loop {
            if self.tx.is_closed() {
                return;
            }
            loop {
                match self.crx.try_recv() {
                    Ok(cmd) => match cmd {
                        Command::Open(u) => {
                            cur = self.open(&u);
                            eof = false;
                            clock = None;
                        }
                        Command::Configure(c) => {
                            if let Some((_, an)) = &mut cur {
                                match an.reconfigure(c.clone()) {
                                    Ok(()) => self.cfg = c,
                                    Err(e) => {
                                        self.send(
                                            DataEvent::Error(format!("configure: {e}")),
                                            false,
                                        );
                                    }
                                }
                            } else {
                                self.cfg = c;
                            }
                        }
                        Command::Pause => paused = true,
                        Command::Resume => {
                            paused = false;
                            clock = None;
                        }
                        Command::Seek(t) => {
                            if let Some((src, _)) = &mut cur {
                                match src.seek(t) {
                                    Ok(()) => {
                                        eof = false;
                                        clock = None;
                                    }
                                    Err(e) => {
                                        self.send(DataEvent::Error(format!("seek: {e}")), false);
                                    }
                                }
                            }
                        }
                    },
                    Err(mpsc::TryRecvError::Closed) => return,
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let Some((src, an)) = cur.as_mut().filter(|_| !paused && !eof) else {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            };
            let fs = src.info().sample_rate.max(1.0);
            // ~120 reads per second of signal keeps latency low without tiny blocks.
            let chunk = ((fs / 120.0) as usize).clamp(256, 1 << 16);
            match src.read(chunk) {
                Ok(Some(block)) => {
                    let n = block.samples.frames() as f64;
                    let frames = an.push(&block);
                    for f in frames {
                        let droppable = self.realtime;
                        if !self.send(DataEvent::Frame(Arc::new(f)), droppable) {
                            return;
                        }
                    }
                    if self.realtime {
                        let (start, done) = clock.get_or_insert((Instant::now(), 0.0));
                        *done += n;
                        let due = *start + Duration::from_secs_f64(*done / fs);
                        let now = Instant::now();
                        if due > now {
                            std::thread::sleep(due - now);
                        } else if now - due > Duration::from_millis(500) {
                            clock = None; // fell behind (slow source): resync
                        }
                    }
                }
                Ok(None) => {
                    eof = true;
                    self.send(DataEvent::Eof, false);
                }
                Err(e) => {
                    eof = true;
                    self.send(DataEvent::Error(format!("source: {e}")), false);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// WebSocket mode

/// What the session does after a server message.
#[derive(Debug)]
pub enum Reaction {
    Event(DataEvent),
    /// Send these control messages (e.g. subscribe after `opened`).
    Reply(Vec<ClientMsg>, Option<DataEvent>),
    Ignore,
}

pub fn hello(token: Option<String>) -> ClientMsg {
    ClientMsg::Hello {
        token,
        client: ClientKind::Client,
        version: "1".into(),
    }
}

pub fn subscribe(stream_ids: Vec<u16>) -> ClientMsg {
    ClientMsg::Subscribe {
        stream_ids,
        kinds: vec![
            FrameKind::PowerDb,
            FrameKind::BandsDb,
            FrameKind::Peaks,
            FrameKind::TimeSamples,
            FrameKind::IqPoints,
        ],
        max_bins: Some(WS_MAX_BINS),
    }
}

/// Map a UI command to a control message (`stream_id` = the session's primary stream).
pub fn command_msg(c: Command, stream_id: u16) -> ClientMsg {
    match c {
        Command::Open(uri) => ClientMsg::Open { uri },
        Command::Configure(config) => ClientMsg::Configure { stream_id, config },
        Command::Pause => ClientMsg::Pause {},
        Command::Resume => ClientMsg::Resume {},
        Command::Seek(t_s) => ClientMsg::Seek { t_s },
    }
}

/// React to one server text message. `open_pending` = we sent `open` and await `opened`.
pub fn handle_text(text: &str, open_pending: bool) -> Reaction {
    let msg: ServerMsg = match serde_json::from_str(text) {
        Ok(m) => m,
        Err(e) => return Reaction::Event(DataEvent::Error(format!("bad server message: {e}"))),
    };
    match msg {
        ServerMsg::HelloOk { server_version } => {
            let status = DataEvent::Connected(format!("server {server_version}"));
            if open_pending {
                Reaction::Event(status)
            } else {
                // Server already has a source: subscribe to its first stream.
                Reaction::Reply(vec![subscribe(vec![0])], Some(status))
            }
        }
        ServerMsg::Opened { source, stream_ids } => {
            let ids = if stream_ids.is_empty() {
                vec![0]
            } else {
                stream_ids
            };
            Reaction::Reply(
                vec![subscribe(ids.clone())],
                Some(DataEvent::Opened(source, ids)),
            )
        }
        ServerMsg::Status { state, message, .. } => match state {
            StreamState::Eof => Reaction::Event(DataEvent::Eof),
            s => Reaction::Event(DataEvent::Status(match message {
                Some(m) => format!("{s:?}: {m}").to_lowercase(),
                None => format!("{s:?}").to_lowercase(),
            })),
        },
        ServerMsg::Error { code, message } => {
            Reaction::Event(DataEvent::Error(format!("{code}: {message}")))
        }
        ServerMsg::Sources { .. } => Reaction::Ignore,
    }
}

pub fn ws_stream(
    url: String,
    token: Option<String>,
    source: Option<String>,
) -> impl Stream<Item = DataEvent> {
    iced::stream::channel(
        LOCAL_QUEUE,
        async move |mut out: mpsc::Sender<DataEvent>| {
            let (ctx, mut crx) = mpsc::unbounded();
            if out.send(DataEvent::Ready(ctx)).await.is_err() {
                return;
            }
            let mut backoff = BACKOFF_MIN;
            let mut source = source;
            loop {
                let reason = match ws_session(&url, &token, &mut source, &mut crx, &mut out).await {
                    Ok(SessionEnd::UiGone) => return,
                    Ok(SessionEnd::Closed(r)) => {
                        backoff = BACKOFF_MIN;
                        r
                    }
                    Err(e) => e,
                };
                let ev = DataEvent::Disconnected {
                    reason,
                    retry_in: backoff,
                };
                if out.send(ev).await.is_err() {
                    return;
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(BACKOFF_MAX);
            }
        },
    )
}

enum SessionEnd {
    UiGone,
    Closed(String),
}

async fn ws_session(
    url: &str,
    token: &Option<String>,
    source: &mut Option<String>,
    crx: &mut mpsc::UnboundedReceiver<Command>,
    out: &mut mpsc::Sender<DataEvent>,
) -> Result<SessionEnd, String> {
    use tokio_tungstenite::tungstenite::Message as Ws;
    use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

    let wcfg = WebSocketConfig {
        max_message_size: Some(sa_core::limits::MAX_WS_MESSAGE),
        max_frame_size: Some(sa_core::limits::MAX_WS_MESSAGE),
        ..WebSocketConfig::default()
    };
    let connect = tokio_tungstenite::connect_async_with_config(url, Some(wcfg), false);
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(5), connect)
        .await
        .map_err(|_| format!("connect {url}: timeout"))?
        .map_err(|e| format!("connect {url}: {e}"))?;

    let text = |m: &ClientMsg| Ws::Text(serde_json::to_string(m).unwrap_or_default());
    ws.send(text(&hello(token.clone())))
        .await
        .map_err(|e| e.to_string())?;
    let mut open_pending = false;
    if let Some(uri) = source.clone() {
        ws.send(text(&ClientMsg::Open { uri }))
            .await
            .map_err(|e| e.to_string())?;
        open_pending = true;
    }
    let mut last_cfg: Option<AnalyzerConfig> = None;
    let mut primary: u16 = 0;
    loop {
        tokio::select! {
            msg = ws.next() => {
                let ev = match msg {
                    None => return Ok(SessionEnd::Closed("closed by server".into())),
                    Some(Err(e)) => return Err(e.to_string()),
                    Some(Ok(Ws::Binary(b))) => match sa_proto::decode(&b) {
                        Ok(f) => Some(DataEvent::Frame(Arc::new(f))),
                        Err(e) => Some(DataEvent::Error(format!("bad frame: {e}"))),
                    },
                    Some(Ok(Ws::Text(t))) => match handle_text(&t, open_pending) {
                        Reaction::Event(e) => Some(e),
                        Reaction::Reply(msgs, e) => {
                            if let Some(DataEvent::Opened(_, ids)) = &e {
                                open_pending = false;
                                primary = ids.first().copied().unwrap_or(0);
                            }
                            for m in &msgs {
                                ws.send(text(m)).await.map_err(|e| e.to_string())?;
                            }
                            // Re-apply a config the user chose before a reconnect.
                            if let Some(c) = &last_cfg
                                && matches!(e, Some(DataEvent::Opened(..)) | Some(DataEvent::Connected(_)))
                            {
                                ws.send(text(&command_msg(Command::Configure(c.clone()), primary)))
                                    .await
                                    .map_err(|e| e.to_string())?;
                            }
                            e
                        }
                        Reaction::Ignore => None,
                    },
                    Some(Ok(Ws::Close(c))) => {
                        return Ok(SessionEnd::Closed(
                            c.map(|c| c.reason.to_string()).unwrap_or_else(|| "closed".into()),
                        ))
                    }
                    Some(Ok(_)) => None,
                };
                if let Some(ev) = ev
                    && out.send(ev).await.is_err()
                {
                    return Ok(SessionEnd::UiGone);
                }
            }
            cmd = crx.next() => {
                let Some(cmd) = cmd else { return Ok(SessionEnd::UiGone) };
                match &cmd {
                    Command::Open(u) => {
                        *source = Some(u.clone());
                        open_pending = true;
                    }
                    Command::Configure(c) => last_cfg = Some(c.clone()),
                    _ => {}
                }
                ws.send(text(&command_msg(cmd, primary))).await.map_err(|e| e.to_string())?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message as Ws;

    fn power(seq: u64) -> SpectrumFrame {
        SpectrumFrame {
            seq,
            t_ns: seq * 1000,
            stream_id: 0,
            kind: FrameKind::PowerDb,
            f_start_hz: 0.0,
            f_step_hz: 12.5,
            data: vec![-40.0, -3.0, -80.0],
            complex_source: false,
            fftshifted: false,
            band_edges_hz: None,
            overload: false,
        }
    }

    async fn next_client_msg(
        ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    ) -> ClientMsg {
        loop {
            match ws.next().await.expect("client msg").expect("ws ok") {
                Ws::Text(t) => return sa_proto::parse_client(&t).expect("valid control msg"),
                _ => continue,
            }
        }
    }

    async fn next_data(s: &mut (impl Stream<Item = DataEvent> + Unpin)) -> DataEvent {
        tokio::time::timeout(Duration::from_secs(10), s.next())
            .await
            .expect("event in time")
            .expect("stream open")
    }

    #[test]
    fn c01_handle_text_messages() {
        let r = handle_text(r#"{"op":"hello_ok","server_version":"0.1"}"#, false);
        assert!(
            matches!(r, Reaction::Reply(ref m, Some(DataEvent::Connected(_))) if m == &vec![subscribe(vec![0])])
        );
        let r = handle_text(r#"{"op":"hello_ok","server_version":"0.1"}"#, true);
        assert!(matches!(r, Reaction::Event(DataEvent::Connected(_))));
        let opened = r#"{"op":"opened","source":{"id":"gen:sine","kind":"generator","sample_rate":48000.0,"center_hz":0.0,"channels":1,"complex":false,"seekable":false,"duration_s":null},"stream_ids":[0,1]}"#;
        match handle_text(opened, true) {
            Reaction::Reply(m, Some(DataEvent::Opened(info, ids))) => {
                assert_eq!(ids, vec![0, 1]);
                assert_eq!(m, vec![subscribe(vec![0, 1])]);
                assert_eq!(info.id, "gen:sine");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            handle_text(r#"{"op":"status","state":"eof"}"#, false),
            Reaction::Event(DataEvent::Eof)
        ));
        assert!(matches!(
            handle_text(r#"{"op":"status","state":"paused","message":"by user"}"#, false),
            Reaction::Event(DataEvent::Status(s)) if s == "paused: by user"
        ));
        assert!(matches!(
            handle_text(r#"{"op":"error","code":"unauthorized","message":"bad token"}"#, false),
            Reaction::Event(DataEvent::Error(s)) if s.contains("unauthorized")
        ));
        assert!(matches!(
            handle_text("not json", false),
            Reaction::Event(DataEvent::Error(_))
        ));
        assert!(matches!(
            handle_text(r#"{"op":"sources","items":[]}"#, false),
            Reaction::Ignore
        ));
    }

    #[test]
    fn c01_commands_map_to_control_messages() {
        assert_eq!(command_msg(Command::Pause, 0), ClientMsg::Pause {});
        assert_eq!(command_msg(Command::Resume, 0), ClientMsg::Resume {});
        assert_eq!(
            command_msg(Command::Seek(2.5), 0),
            ClientMsg::Seek { t_s: 2.5 }
        );
        assert_eq!(
            command_msg(Command::Open("gen:noise".into()), 0),
            ClientMsg::Open {
                uri: "gen:noise".into()
            }
        );
        let c = default_config();
        assert!(c.validate().is_ok());
        assert_eq!(
            command_msg(Command::Configure(c.clone()), 2),
            ClientMsg::Configure {
                stream_id: 2,
                config: c
            }
        );
    }

    /// Tiny in-test server: hello → open → opened → subscribe → frames; then it drops the
    /// connection and the client reconnects and handshakes again.
    #[tokio::test]
    async fn c01_ws_session_handshake_frames_commands_and_reconnect() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for round in 0..2u64 {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                match next_client_msg(&mut ws).await {
                    ClientMsg::Hello {
                        token,
                        client,
                        version,
                    } => {
                        assert_eq!(token.as_deref(), Some("s3cret"));
                        assert_eq!(client, ClientKind::Client);
                        assert_eq!(version, "1");
                    }
                    m => panic!("expected hello, got {m:?}"),
                }
                assert_eq!(
                    next_client_msg(&mut ws).await,
                    ClientMsg::Open {
                        uri: "gen:sine".into()
                    }
                );
                let send = |m: &ServerMsg| Ws::Text(serde_json::to_string(m).unwrap());
                ws.send(send(&ServerMsg::HelloOk {
                    server_version: "t".into(),
                }))
                .await
                .unwrap();
                let info = sa_ingest::list_sources().into_iter().next().unwrap();
                ws.send(send(&ServerMsg::Opened {
                    source: info,
                    stream_ids: vec![0],
                }))
                .await
                .unwrap();
                assert_eq!(next_client_msg(&mut ws).await, subscribe(vec![0]));
                for seq in 0..3 {
                    ws.send(Ws::Binary(sa_proto::encode(&power(round * 10 + seq))))
                        .await
                        .unwrap();
                }
                ws.send(Ws::Binary(vec![1, 2, 3])).await.unwrap(); // garbage frame
                if round == 0 {
                    assert_eq!(next_client_msg(&mut ws).await, ClientMsg::Pause {});
                    drop(ws); // abrupt disconnect → client must reconnect
                } else {
                    let _ = ws.close(None).await;
                }
            }
        });

        let url = format!("ws://{addr}/ws");
        let mut s = Box::pin(ws_stream(
            url,
            Some("s3cret".into()),
            Some("gen:sine".into()),
        ));
        let DataEvent::Ready(cmd) = next_data(&mut s).await else {
            panic!("first event must be Ready")
        };
        let mut seqs = Vec::new();
        let mut bad_frames = 0;
        let mut disconnects = 0;
        let mut opened = 0;
        while seqs.len() < 6 {
            match next_data(&mut s).await {
                DataEvent::Frame(f) => {
                    assert_eq!(f.data, vec![-40.0, -3.0, -80.0]);
                    seqs.push(f.seq);
                    if seqs.len() == 3 {
                        cmd.unbounded_send(Command::Pause).unwrap();
                    }
                }
                DataEvent::Error(e) => {
                    assert!(e.starts_with("bad frame"), "{e}");
                    bad_frames += 1;
                }
                DataEvent::Disconnected { retry_in, .. } => {
                    assert!(retry_in >= BACKOFF_MIN);
                    disconnects += 1;
                }
                DataEvent::Opened(..) => opened += 1,
                DataEvent::Connected(_) | DataEvent::Status(_) => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(seqs, vec![0, 1, 2, 10, 11, 12]);
        assert_eq!(opened, 2);
        assert!(disconnects >= 1);
        assert!(bad_frames >= 1);
        server.await.unwrap();
    }

    #[test]
    fn c01_local_stream_emits_all_frame_kinds() {
        let mut s = Box::pin(local_stream("gen:qpsk?iq=1&fs=48000".into(), false));
        let mut kinds = std::collections::HashSet::new();
        futures::executor::block_on(async {
            // Keep the command sender alive: dropping it ends the worker.
            let Some(DataEvent::Ready(_cmd)) = s.next().await else {
                panic!("first event must be Ready")
            };
            while kinds.len() < 5 {
                match s.next().await {
                    Some(DataEvent::Frame(f)) => {
                        kinds.insert(f.kind);
                    }
                    Some(_) => {}
                    None => panic!("stream ended early; kinds {kinds:?}"),
                }
            }
        });
        assert_eq!(kinds.len(), 5);
    }

    #[test]
    fn c01_local_stream_bad_uri_reports_error() {
        let mut s = Box::pin(local_stream("bogus:nothing".into(), false));
        futures::executor::block_on(async {
            assert!(matches!(s.next().await, Some(DataEvent::Ready(_))));
            assert!(matches!(s.next().await, Some(DataEvent::Error(e)) if e.contains("bogus")));
        });
    }
}
