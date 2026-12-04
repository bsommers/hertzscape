//! The hub: sources, ingest threads, analyzers and per-client bounded queues.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, mpsc};
use std::time::{Duration, Instant};

use sa_core::limits::MAX_CLIENTS;
use sa_core::{
    AnalyzerConfig, AnalyzerStats, ConfigError, FrameKind, Source, SourceError, SourceInfo,
    SourceKind, SpectrumFrame,
};
use sa_dsp::Analyzer;
use sa_proto::{ClientKind, ServerMsg, StreamState};
use serde::Serialize;

use crate::d2::{ClientDesc, PipelineDesc, SourceDesc};

/// How file-like sources are paced. Live sources (stdin, tcp, audio, SDR) pace themselves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pacing {
    /// Emit at `speed` × real time on the source clock (1.0 = real time).
    RealTime { speed: f64 },
    /// As fast as the source can be read.
    Unpaced,
}

#[derive(Clone, Debug)]
pub struct HubOptions {
    pub pacing: Pacing,
    /// Config for newly opened sources.
    pub default_config: AnalyzerConfig,
    /// Frames queued per client before the oldest is dropped.
    pub client_queue: usize,
    /// A client that has dropped frames continuously for this long is evicted.
    pub evict_after: Duration,
}

impl Default for HubOptions {
    fn default() -> Self {
        Self {
            pacing: Pacing::RealTime { speed: 1.0 },
            default_config: AnalyzerConfig::default(),
            client_queue: 64,
            evict_after: Duration::from_secs(5),
        }
    }
}

#[derive(thiserror::Error, Debug)]
pub enum HubError {
    #[error("source: {0}")]
    Source(#[from] SourceError),
    #[error("config: {0}")]
    Config(#[from] ConfigError),
    #[error("unknown stream {0}")]
    UnknownStream(u16),
    #[error("stream ids exhausted")]
    StreamIdsExhausted,
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("server is shutting down")]
    ShuttingDown,
}

impl HubError {
    /// Stable snake_case code for `ServerMsg::Error`.
    pub fn code(&self) -> &'static str {
        match self {
            HubError::Source(SourceError::Limit { .. }) => "limit",
            HubError::Source(_) => "source",
            HubError::Config(_) => "bad_config",
            HubError::UnknownStream(_) => "unknown_stream",
            HubError::StreamIdsExhausted => "limit",
            HubError::Forbidden(_) => "forbidden",
            HubError::Unsupported(_) => "unsupported",
            HubError::ShuttingDown => "shutting_down",
        }
    }
}

/// Result of `open`.
#[derive(Clone, Debug, Serialize)]
pub struct Opened {
    pub source: SourceInfo,
    pub stream_ids: Vec<u16>,
    /// The URI was already open; nothing new was created (S-05).
    pub already_open: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SourceStatus {
    pub uri: String,
    pub info: SourceInfo,
    pub stream_ids: Vec<u16>,
    pub state: StreamState,
    pub message: Option<String>,
    pub stats: AnalyzerStats,
    pub config: AnalyzerConfig,
}

#[derive(Clone, Debug, Serialize)]
pub struct ClientStatus {
    pub id: u64,
    pub kind: ClientKind,
    pub peer: String,
    pub subscribed: Vec<u16>,
    pub queued: usize,
    pub sent: u64,
    pub dropped: u64,
}

enum Cmd {
    Configure(AnalyzerConfig),
    Pause,
    Resume,
    Seek(f64),
}

struct Runtime {
    state: StreamState,
    message: Option<String>,
    stats: AnalyzerStats,
    config: AnalyzerConfig,
}

pub(crate) struct SourceEntry {
    uri: String,
    info: SourceInfo,
    stream_ids: Vec<u16>,
    cmd: Mutex<mpsc::Sender<Cmd>>,
    rt: Mutex<Runtime>,
}

impl SourceEntry {
    fn send(&self, c: Cmd) {
        let _ = lock(&self.cmd).send(c);
    }
    fn state(&self) -> StreamState {
        lock(&self.rt).state
    }
}

/// What a client wants to receive.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Subscription {
    pub streams: HashSet<u16>,
    pub kinds: HashSet<FrameKind>,
    pub max_bins: Option<u32>,
}

pub(crate) enum Out {
    Text(String),
    Frame(Arc<SpectrumFrame>, Option<u32>),
    Close(u16, String),
}

struct QState {
    ctrl: VecDeque<String>,
    frames: VecDeque<Arc<SpectrumFrame>>,
    close: Option<(u16, String)>,
    sub: Option<Subscription>,
    sent: u64,
    dropped: u64,
    /// Set by the first drop since the writer last made progress.
    dropping_since: Option<Instant>,
}

const CTRL_QUEUE: usize = 256;

/// One connected (authenticated) client: a bounded drop-oldest queue drained by its writer.
pub(crate) struct ClientQueue {
    pub id: u64,
    pub kind: ClientKind,
    pub peer: SocketAddr,
    pub notify: tokio::sync::Notify,
    q: Mutex<QState>,
    cap: usize,
    evict_after: Duration,
    evicted: AtomicBool,
    evicted_total: Arc<AtomicU64>,
}

impl ClientQueue {
    fn push_frame(&self, f: &Arc<SpectrumFrame>) {
        let mut q = lock(&self.q);
        match &q.sub {
            Some(s) if s.streams.contains(&f.stream_id) && s.kinds.contains(&f.kind) => {}
            _ => return,
        }
        if q.frames.len() >= self.cap {
            q.frames.pop_front();
            q.dropped += 1;
            let since = *q.dropping_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= self.evict_after {
                self.mark_evicted();
            }
        }
        q.frames.push_back(f.clone());
        drop(q);
        self.notify.notify_one();
    }

    pub fn push_ctrl(&self, m: &ServerMsg) {
        let s = serde_json::to_string(m).expect("ServerMsg serializes");
        let mut q = lock(&self.q);
        if q.ctrl.len() >= CTRL_QUEUE {
            q.ctrl.pop_front();
            q.dropped += 1;
        }
        q.ctrl.push_back(s);
        drop(q);
        self.notify.notify_one();
    }

    /// Queues a close frame; the writer sends pending control messages first, then closes.
    pub fn push_close(&self, code: u16, reason: &str) {
        let mut q = lock(&self.q);
        if q.close.is_none() {
            q.close = Some((code, reason.to_string()));
        }
        drop(q);
        self.notify.notify_one();
    }

    pub fn pop(&self) -> Option<Out> {
        let mut q = lock(&self.q);
        if let Some(s) = q.ctrl.pop_front() {
            return Some(Out::Text(s));
        }
        if let Some(c) = q.close.take() {
            return Some(Out::Close(c.0, c.1));
        }
        let f = q.frames.pop_front()?;
        q.sent += 1;
        q.dropping_since = None;
        let mb = q.sub.as_ref().and_then(|s| s.max_bins);
        Some(Out::Frame(f, mb))
    }

    pub fn set_subscription(&self, sub: Subscription) {
        let mut q = lock(&self.q);
        if q.sub.as_ref() != Some(&sub) {
            // Drop queued frames that the new subscription no longer wants.
            q.frames
                .retain(|f| sub.streams.contains(&f.stream_id) && sub.kinds.contains(&f.kind));
            q.sub = Some(sub);
        }
    }

    /// True once the client has dropped continuously for `evict_after`.
    pub fn check_evict(&self) -> bool {
        if self.evicted.load(Ordering::Acquire) {
            return true;
        }
        let q = lock(&self.q);
        if q.dropping_since
            .is_some_and(|s| s.elapsed() >= self.evict_after)
        {
            drop(q);
            self.mark_evicted();
            return true;
        }
        false
    }

    fn mark_evicted(&self) {
        if !self.evicted.swap(true, Ordering::AcqRel) {
            self.evicted_total.fetch_add(1, Ordering::Relaxed);
            self.notify.notify_one();
        }
    }

    fn status(&self) -> ClientStatus {
        let q = lock(&self.q);
        let mut subscribed: Vec<u16> = q
            .sub
            .as_ref()
            .map(|s| s.streams.iter().copied().collect())
            .unwrap_or_default();
        subscribed.sort_unstable();
        ClientStatus {
            id: self.id,
            kind: self.kind,
            peer: self.peer.to_string(),
            subscribed,
            queued: q.frames.len(),
            sent: q.sent,
            dropped: q.dropped,
        }
    }
}

pub(crate) struct Shared {
    opts: HubOptions,
    sources: Mutex<Sources>,
    clients: RwLock<HashMap<u64, Arc<ClientQueue>>>,
    next_client: AtomicU64,
    latest: Mutex<HashMap<(u16, u8), Arc<SpectrumFrame>>>,
    shutdown: AtomicBool,
    evicted_total: Arc<AtomicU64>,
    lan_restricted: AtomicBool,
    connections: AtomicUsize,
}

#[derive(Default)]
struct Sources {
    list: Vec<Arc<SourceEntry>>,
    next_stream: u32,
}

/// Cheaply clonable handle to the hub.
#[derive(Clone)]
pub struct Hub {
    inner: Arc<Shared>,
}

/// Held for the life of a WebSocket connection; frees a client slot on drop.
pub(crate) struct Slot(Arc<Shared>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::AcqRel);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Default for Hub {
    fn default() -> Self {
        Self::new(HubOptions::default())
    }
}

impl Hub {
    pub fn new(opts: HubOptions) -> Self {
        Self {
            inner: Arc::new(Shared {
                opts,
                sources: Mutex::new(Sources::default()),
                clients: RwLock::new(HashMap::new()),
                next_client: AtomicU64::new(1),
                latest: Mutex::new(HashMap::new()),
                shutdown: AtomicBool::new(false),
                evicted_total: Arc::new(AtomicU64::new(0)),
                lan_restricted: AtomicBool::new(false),
                connections: AtomicUsize::new(0),
            }),
        }
    }

    pub fn options(&self) -> &HubOptions {
        &self.inner.opts
    }

    /// Opens a source by URI (blocking: may connect or read headers). Idempotent: an
    /// already-open URI returns its existing streams (S-05). A source that ended in error
    /// is replaced.
    pub fn open(&self, uri: &str) -> Result<Opened, HubError> {
        if let Some(o) = self.find_open(uri) {
            return Ok(o);
        }
        let src = sa_ingest::open_source(uri)?;
        self.open_boxed(uri, src)
    }

    /// `open` for network clients: when the server is reachable from the LAN without a token,
    /// only generator sources may be opened remotely (no file reads, stdin or outbound
    /// connections on behalf of anonymous peers).
    pub fn open_remote(&self, uri: &str) -> Result<Opened, HubError> {
        if self.inner.lan_restricted.load(Ordering::Relaxed) && !uri.starts_with("gen:") {
            return Err(HubError::Forbidden(
                "only gen: sources may be opened remotely on an unauthenticated LAN server".into(),
            ));
        }
        self.open(uri)
    }

    pub(crate) fn set_lan_restricted(&self, v: bool) {
        self.inner.lan_restricted.store(v, Ordering::Relaxed);
    }

    fn find_open(&self, uri: &str) -> Option<Opened> {
        let s = lock(&self.inner.sources);
        s.list
            .iter()
            .find(|e| e.uri == uri && e.state() != StreamState::Error)
            .map(|e| Opened {
                source: e.info.clone(),
                stream_ids: e.stream_ids.clone(),
                already_open: true,
            })
    }

    /// Registers an already-built source under `uri` and starts its ingest thread.
    pub fn open_boxed(&self, uri: &str, src: Box<dyn Source>) -> Result<Opened, HubError> {
        if self.inner.shutdown.load(Ordering::Acquire) {
            return Err(HubError::ShuttingDown);
        }
        let info = src.info().clone();
        let count: u32 = if info.complex {
            1
        } else {
            info.channels.max(1) as u32
        };
        let mut s = lock(&self.inner.sources);
        if let Some(e) = s
            .list
            .iter()
            .find(|e| e.uri == uri && e.state() != StreamState::Error)
        {
            return Ok(Opened {
                source: e.info.clone(),
                stream_ids: e.stream_ids.clone(),
                already_open: true,
            });
        }
        s.list.retain(|e| e.uri != uri);
        let base = s.next_stream;
        if base + count > u16::MAX as u32 + 1 {
            return Err(HubError::StreamIdsExhausted);
        }
        s.next_stream = base + count;
        let stream_ids: Vec<u16> = (base..base + count).map(|i| i as u16).collect();
        let (tx, rx) = mpsc::channel();
        let entry = Arc::new(SourceEntry {
            uri: uri.to_string(),
            info: info.clone(),
            stream_ids: stream_ids.clone(),
            cmd: Mutex::new(tx),
            rt: Mutex::new(Runtime {
                state: StreamState::Running,
                message: None,
                stats: AnalyzerStats::default(),
                config: self.inner.opts.default_config.clone(),
            }),
        });
        s.list.push(entry.clone());
        drop(s);
        let shared = self.inner.clone();
        std::thread::Builder::new()
            .name(format!("hertzscape-ingest-{base}"))
            .spawn(move || ingest(shared, entry, src, rx))
            .map_err(SourceError::Io)?;
        Ok(Opened {
            source: info,
            stream_ids,
            already_open: false,
        })
    }

    fn entry_for(&self, stream_id: u16) -> Result<Arc<SourceEntry>, HubError> {
        lock(&self.inner.sources)
            .list
            .iter()
            .find(|e| e.stream_ids.contains(&stream_id))
            .cloned()
            .ok_or(HubError::UnknownStream(stream_id))
    }

    pub fn has_stream(&self, stream_id: u16) -> bool {
        self.entry_for(stream_id).is_ok()
    }

    /// Replaces the analyzer config of the source behind `stream_id`. Returns `false` when
    /// the config is unchanged (idempotent: nothing is reset, S-05).
    pub fn configure(&self, stream_id: u16, cfg: AnalyzerConfig) -> Result<bool, HubError> {
        cfg.validate()?;
        let e = self.entry_for(stream_id)?;
        // Z-04: reject a zoom outside this source's band here, so the client gets the error
        // as the reply instead of a later broadcast from the analyzer thread.
        if e.info.sample_rate.is_finite() && e.info.sample_rate > 0.0 {
            cfg.validate_for_source(e.info.sample_rate, e.info.center_hz, e.info.complex)?;
        }
        let mut rt = lock(&e.rt);
        if rt.config == cfg {
            return Ok(false);
        }
        rt.config = cfg.clone();
        drop(rt);
        e.send(Cmd::Configure(cfg));
        Ok(true)
    }

    pub fn stream_state(&self, stream_id: u16) -> Option<StreamState> {
        self.entry_for(stream_id).ok().map(|e| e.state())
    }

    pub fn pause(&self) {
        for e in self.entries() {
            e.send(Cmd::Pause);
        }
        self.set_all_state(StreamState::Paused);
    }

    pub fn resume(&self) {
        for e in self.entries() {
            e.send(Cmd::Resume);
        }
        self.set_all_state(StreamState::Running);
    }

    fn set_all_state(&self, st: StreamState) {
        for e in self.entries() {
            let mut rt = lock(&e.rt);
            if matches!(rt.state, StreamState::Running | StreamState::Paused) {
                rt.state = st;
            }
        }
        self.broadcast(&ServerMsg::Status {
            state: st,
            message: None,
            stats: None,
        });
    }

    /// Seeks every seekable source. Errors when none is seekable.
    pub fn seek(&self, t_s: f64) -> Result<(), HubError> {
        if !t_s.is_finite() || t_s < 0.0 {
            return Err(HubError::Unsupported(format!("seek to {t_s}")));
        }
        let seekable: Vec<_> = self
            .entries()
            .into_iter()
            .filter(|e| e.info.seekable)
            .collect();
        if seekable.is_empty() {
            return Err(HubError::Unsupported("no seekable source is open".into()));
        }
        for e in seekable {
            e.send(Cmd::Seek(t_s));
        }
        Ok(())
    }

    fn entries(&self) -> Vec<Arc<SourceEntry>> {
        lock(&self.inner.sources).list.clone()
    }

    pub fn sources(&self) -> Vec<SourceStatus> {
        self.entries()
            .iter()
            .map(|e| {
                let rt = lock(&e.rt);
                SourceStatus {
                    uri: e.uri.clone(),
                    info: e.info.clone(),
                    stream_ids: e.stream_ids.clone(),
                    state: rt.state,
                    message: rt.message.clone(),
                    stats: rt.stats.clone(),
                    config: rt.config.clone(),
                }
            })
            .collect()
    }

    pub fn clients(&self) -> Vec<ClientStatus> {
        let mut v: Vec<_> = self
            .inner
            .clients
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|c| c.status())
            .collect();
        v.sort_by_key(|c| c.id);
        v
    }

    /// Clients evicted for dropping continuously (S-02).
    pub fn evicted_total(&self) -> u64 {
        self.inner.evicted_total.load(Ordering::Relaxed)
    }

    /// Latest frame of every kind for `stream_id`, ordered by kind.
    pub fn snapshot(&self, stream_id: u16) -> Vec<Arc<SpectrumFrame>> {
        let l = lock(&self.inner.latest);
        let mut v: Vec<_> = l
            .iter()
            .filter(|((s, _), _)| *s == stream_id)
            .map(|(_, f)| f.clone())
            .collect();
        v.sort_by_key(|f| f.kind as u8);
        v
    }

    pub fn pipeline(&self) -> PipelineDesc {
        PipelineDesc {
            sources: self
                .sources()
                .into_iter()
                .map(|s| SourceDesc {
                    uri: s.uri,
                    info: s.info,
                    stream_ids: s.stream_ids,
                    config: s.config,
                    state: s.state,
                })
                .collect(),
            clients: self
                .clients()
                .into_iter()
                .map(|c| ClientDesc {
                    id: c.id,
                    kind: c.kind,
                    peer: c.peer,
                    streams: c.subscribed,
                    dropped: c.dropped,
                })
                .collect(),
        }
    }

    /// Stops every ingest thread (at its next block boundary) and refuses new sources.
    pub fn shutdown(&self) {
        self.inner.shutdown.store(true, Ordering::Release);
    }

    pub(crate) fn try_acquire_slot(&self) -> Option<Slot> {
        let c = &self.inner.connections;
        let mut n = c.load(Ordering::Acquire);
        loop {
            if n >= MAX_CLIENTS {
                return None;
            }
            match c.compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Slot(self.inner.clone())),
                Err(cur) => n = cur,
            }
        }
    }

    pub(crate) fn register_client(&self, peer: SocketAddr, kind: ClientKind) -> Arc<ClientQueue> {
        let id = self.inner.next_client.fetch_add(1, Ordering::Relaxed);
        let q = Arc::new(ClientQueue {
            id,
            kind,
            peer,
            notify: tokio::sync::Notify::new(),
            q: Mutex::new(QState {
                ctrl: VecDeque::new(),
                frames: VecDeque::new(),
                close: None,
                sub: None,
                sent: 0,
                dropped: 0,
                dropping_since: None,
            }),
            cap: self.inner.opts.client_queue.max(1),
            evict_after: self.inner.opts.evict_after,
            evicted: AtomicBool::new(false),
            evicted_total: self.inner.evicted_total.clone(),
        });
        self.inner
            .clients
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, q.clone());
        q
    }

    pub(crate) fn unregister_client(&self, id: u64) {
        self.inner
            .clients
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
    }

    pub(crate) fn broadcast(&self, m: &ServerMsg) {
        self.inner.broadcast(m);
    }
}

impl Shared {
    fn publish(&self, f: SpectrumFrame) {
        let f = Arc::new(f);
        lock(&self.latest).insert((f.stream_id, f.kind as u8), f.clone());
        for c in self
            .clients
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            c.push_frame(&f);
        }
    }

    fn broadcast(&self, m: &ServerMsg) {
        for c in self
            .clients
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            c.push_ctrl(m);
        }
    }

    fn stopping(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }
}

/// Real-time pacing on the source clock.
struct Pacer {
    speed: f64,
    fs: f64,
    origin: Option<(Instant, u64)>,
}

impl Pacer {
    fn reset(&mut self) {
        self.origin = None;
    }

    /// Sleeps until `n` more samples are due. Returns early on shutdown.
    fn wait(&mut self, n: u64, shared: &Shared) {
        let (start, done) = self.origin.get_or_insert((Instant::now(), 0));
        *done += n;
        let target = *start + Duration::from_secs_f64(*done as f64 / self.fs / self.speed);
        let now = Instant::now();
        if now > target + Duration::from_millis(500) {
            // Fell behind (slow host or a stall): resync instead of bursting to catch up.
            self.origin = Some((now, 0));
            return;
        }
        while !shared.stopping() {
            let now = Instant::now();
            if now >= target {
                break;
            }
            std::thread::sleep((target - now).min(Duration::from_millis(50)));
        }
    }
}

fn ingest(
    shared: Arc<Shared>,
    entry: Arc<SourceEntry>,
    mut src: Box<dyn Source>,
    rx: mpsc::Receiver<Cmd>,
) {
    let info = src.info().clone();
    let set = |state: StreamState, message: Option<String>, stats: Option<AnalyzerStats>| {
        let mut rt = lock(&entry.rt);
        rt.state = state;
        rt.message = message.clone();
        if let Some(s) = &stats {
            rt.stats = s.clone();
        }
        drop(rt);
        shared.broadcast(&ServerMsg::Status {
            state,
            message,
            stats,
        });
    };
    let cfg = lock(&entry.rt).config.clone();
    let mut an = match Analyzer::new(cfg, &info) {
        Ok(a) => a,
        Err(e) => {
            set(
                StreamState::Error,
                Some(format!("{}: analyzer: {e}", entry.uri)),
                None,
            );
            return;
        }
    };
    let fs = if info.sample_rate.is_finite() && info.sample_rate > 0.0 {
        info.sample_rate
    } else {
        48_000.0
    };
    let chunk = ((fs / 200.0) as usize).clamp(256, 65_536);
    let mut pacer = match shared.opts.pacing {
        Pacing::RealTime { speed }
            if speed.is_finite()
                && speed > 0.0
                && matches!(info.kind, SourceKind::Generator | SourceKind::File) =>
        {
            Some(Pacer {
                speed,
                fs,
                origin: None,
            })
        }
        _ => None,
    };
    let mut paused = false;
    let mut ended = false;
    // Network sources reconnect inside `read` (with their own backoff); keep calling it after a
    // transient error instead of stopping, and report the state only on transitions.
    let reconnects = matches!(
        info.kind,
        SourceKind::RtlTcp | SourceKind::Tcp | SourceKind::WebSocket | SourceKind::Soapy
    );
    let mut reconnecting = false;
    loop {
        if shared.stopping() {
            return;
        }
        let idle = paused || ended;
        let cmd = if idle {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(c) => Some(c),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.try_recv() {
                Ok(c) => Some(c),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        };
        if let Some(c) = cmd {
            match c {
                Cmd::Configure(cfg) => {
                    if let Err(e) = an.reconfigure(cfg) {
                        shared.broadcast(&ServerMsg::Error {
                            code: "bad_config".into(),
                            message: e.to_string(),
                        });
                    }
                }
                Cmd::Pause => paused = true,
                Cmd::Resume => {
                    paused = false;
                    if let Some(p) = &mut pacer {
                        p.reset();
                    }
                }
                Cmd::Seek(t) => match src.seek(t) {
                    Ok(()) => {
                        ended = false;
                        if let Some(p) = &mut pacer {
                            p.reset();
                        }
                        let st = if paused {
                            StreamState::Paused
                        } else {
                            StreamState::Running
                        };
                        set(st, Some(format!("{}: seek {t} s", entry.uri)), None);
                    }
                    Err(e) => shared.broadcast(&ServerMsg::Error {
                        code: "seek".into(),
                        message: format!("{}: {e}", entry.uri),
                    }),
                },
            }
            continue;
        }
        if idle {
            continue;
        }
        match src.read(chunk) {
            Ok(Some(block)) => {
                if reconnecting {
                    reconnecting = false;
                    let st = if paused {
                        StreamState::Paused
                    } else {
                        StreamState::Running
                    };
                    set(st, Some(format!("{}: reconnected", entry.uri)), None);
                }
                if let Some(p) = &mut pacer {
                    p.wait(block.samples.frames() as u64, &shared);
                }
                let frames = an.push(&block);
                lock(&entry.rt).stats = an.stats();
                for mut f in frames {
                    let Some(&id) = entry.stream_ids.get(f.stream_id as usize) else {
                        continue;
                    };
                    f.stream_id = id;
                    shared.publish(f);
                }
            }
            Ok(None) => {
                ended = true;
                set(
                    StreamState::Eof,
                    Some(format!("{}: end of stream", entry.uri)),
                    Some(an.stats()),
                );
            }
            Err(e)
                if reconnects
                    && (matches!(e, SourceError::Disconnected | SourceError::Timeout)
                        || (reconnecting && matches!(e, SourceError::Io(_)))) =>
            {
                // S-07: a dropped or stalled network source is retried, not abandoned.
                if !reconnecting {
                    reconnecting = true;
                    set(
                        StreamState::Error,
                        Some(format!("{}: {e} (reconnecting)", entry.uri)),
                        Some(an.stats()),
                    );
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e) => {
                // S-06: report and stop this source; the server and other sources keep going.
                set(
                    StreamState::Error,
                    Some(format!("{}: {e}", entry.uri)),
                    Some(an.stats()),
                );
                return;
            }
        }
    }
}
