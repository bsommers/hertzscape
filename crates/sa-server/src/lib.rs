//! sa-server: the Hertzscape hub and its WebSocket/REST front door.
//!
//! Shape (plan §3, task T7): a [`Hub`] owns sources; each source gets one ingest thread that
//! calls the blocking `Source::read`, runs an `sa_dsp::Analyzer` and fans frames out to
//! per-client bounded queues (drop-oldest, drops counted, a client that drops continuously
//! for `evict_after` is evicted). Consumers never block the ingest thread.
//!
//! Surfaces: `/ws` (control JSON + binary `GLF1` frames), REST mirror under `/api`,
//! `/healthz`, and optional static hosting of the web viewer. See
//! `specs/001-neon-spectrum/contracts/wire-frame.md` and `contracts/surfaces.md`.

mod d2;
mod http;
mod hub;
mod ws;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

pub use d2::{ClientDesc, PipelineDesc, SourceDesc, pipeline_d2};
pub use http::FrameJson;
pub use hub::{
    ClientStatus, Hub, HubError, HubOptions, Opened, Pacing, RecordPolicy, SourceStatus,
};

/// Server settings. `Default` binds 127.0.0.1:7878 with no token.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub bind: SocketAddr,
    /// Required in `hello` (WS) and as `Authorization: Bearer` (REST) when set.
    pub token: Option<String>,
    /// Allows a non-loopback bind without a token (explicit opt-in).
    pub insecure_lan: bool,
    /// Directory served at `/` (the web viewer). `None` → no static hosting.
    pub web_dir: Option<PathBuf>,
    /// Extra origin allowed for CORS and WebSocket `Origin`; same-origin only when `None`.
    pub cors: Option<String>,
    /// How long a client must wait for its first `hello`.
    pub hello_timeout: Duration,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 7878)),
            token: None,
            insecure_lan: false,
            web_dir: None,
            cors: None,
            hello_timeout: Duration::from_secs(10),
        }
    }
}

#[derive(thiserror::Error, Debug)]
pub enum ServerError {
    /// S-03: a non-loopback bind without `--token` or `--insecure-lan`.
    #[error(
        "refusing to bind {0}: a non-loopback address requires --token <t> (or --insecure-lan to accept unauthenticated LAN clients)"
    )]
    InsecureBind(SocketAddr),
    #[error("empty token")]
    EmptyToken,
    #[error("--cors origin {0:?} must look like http(s)://host[:port]")]
    BadCors(String),
    #[error("bind {addr}: {source}")]
    Bind {
        addr: SocketAddr,
        source: std::io::Error,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl ServerConfig {
    /// S-03 policy: loopback is always fine; anything else needs a token or explicit opt-in.
    pub fn check_security(&self) -> Result<(), ServerError> {
        if self.token.as_deref() == Some("") {
            return Err(ServerError::EmptyToken);
        }
        if let Some(o) = &self.cors {
            let ok = (o.starts_with("http://") || o.starts_with("https://"))
                && axum::http::HeaderValue::from_str(o).is_ok()
                && !o.ends_with('/');
            if !ok {
                return Err(ServerError::BadCors(o.clone()));
            }
        }
        if !self.bind.ip().is_loopback() && self.token.is_none() && !self.insecure_lan {
            return Err(ServerError::InsecureBind(self.bind));
        }
        Ok(())
    }

    /// True when anyone on the network can reach the server without a token.
    pub(crate) fn open_to_lan(&self) -> bool {
        !self.bind.ip().is_loopback() && self.token.is_none()
    }
}

/// Constant-time byte comparison (length is not secret).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for (x, y) in a.iter().zip(b) {
        d |= x ^ y;
    }
    std::hint::black_box(d) == 0
}

/// A running server. Dropping it (or calling [`RunningServer::shutdown`]) stops the HTTP
/// listener and every ingest thread.
pub struct RunningServer {
    pub addr: SocketAddr,
    pub hub: Hub,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
}

impl RunningServer {
    pub fn shutdown(&mut self) {
        self.hub.shutdown();
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }

    /// Waits until the server task ends (after `shutdown`, or on an I/O error).
    pub async fn wait(mut self) -> std::io::Result<()> {
        match self.task.take() {
            Some(t) => t.await.unwrap_or_else(|e| Err(std::io::Error::other(e))),
            None => Ok(()),
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Checks the security policy, binds, and serves in a background task.
pub async fn start(cfg: ServerConfig, hub: Hub) -> Result<RunningServer, ServerError> {
    cfg.check_security()?;
    hub.set_lan_restricted(cfg.open_to_lan());
    let listener = tokio::net::TcpListener::bind(cfg.bind)
        .await
        .map_err(|source| ServerError::Bind {
            addr: cfg.bind,
            source,
        })?;
    let addr = listener.local_addr()?;
    let app = http::router(cfg, hub.clone());
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            let _ = rx.await;
        })
        .await
    });
    Ok(RunningServer {
        addr,
        hub,
        stop: Some(tx),
        task: Some(task),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s03_policy() {
        let mut c = ServerConfig::default();
        assert!(c.check_security().is_ok());
        c.bind = "0.0.0.0:7878".parse().unwrap();
        assert!(matches!(
            c.check_security(),
            Err(ServerError::InsecureBind(_))
        ));
        c.token = Some("t".into());
        assert!(c.check_security().is_ok());
        c.token = Some(String::new());
        assert!(matches!(c.check_security(), Err(ServerError::EmptyToken)));
        c.token = None;
        c.insecure_lan = true;
        assert!(c.check_security().is_ok());
        c.bind = "[::1]:1".parse().unwrap();
        c.insecure_lan = false;
        assert!(c.check_security().is_ok());
    }

    #[test]
    fn ct_eq_basics() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"abcd"));
        assert!(ct_eq(b"", b""));
    }
}
