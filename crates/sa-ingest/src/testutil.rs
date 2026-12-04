//! Test helpers (feature `test-util`): a fake `rtl_tcp` server that records the commands
//! it receives.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What the fake server does after sending its payload on a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterPayload {
    /// Close the socket (client sees EOF -> `Disconnected`).
    Close,
    /// Keep the socket open but send nothing for this long (client sees `Timeout`).
    Stall(Duration),
}

#[derive(Clone, Debug)]
pub struct FakeRtlTcpConfig {
    /// The 12-byte header; defaults to "RTL0", tuner 5 (R820T), 29 gains.
    pub header: Vec<u8>,
    /// cu8 IQ bytes sent after the header on every connection.
    pub payload: Vec<u8>,
    pub after: AfterPayload,
    /// Connections accepted before the server stops listening.
    pub max_conns: usize,
}

impl Default for FakeRtlTcpConfig {
    fn default() -> Self {
        let mut header = b"RTL0".to_vec();
        header.extend(5u32.to_be_bytes());
        header.extend(29u32.to_be_bytes());
        Self {
            header,
            payload: Vec::new(),
            after: AfterPayload::Close,
            max_conns: 1,
        }
    }
}

/// A background rtl_tcp server on 127.0.0.1.
pub struct FakeRtlTcp {
    pub addr: SocketAddr,
    commands: Arc<Mutex<Vec<(u8, u32)>>>,
    conns: Arc<Mutex<usize>>,
    _thread: JoinHandle<()>,
}

impl FakeRtlTcp {
    pub fn start(cfg: FakeRtlTcpConfig) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let commands = Arc::new(Mutex::new(Vec::new()));
        let conns = Arc::new(Mutex::new(0));
        let (cmds, cn) = (commands.clone(), conns.clone());
        let thread = std::thread::spawn(move || {
            for _ in 0..cfg.max_conns {
                let Ok((sock, _)) = listener.accept() else {
                    return;
                };
                *cn.lock().unwrap() += 1;
                serve(sock, &cfg, cmds.clone());
            }
        });
        Ok(Self {
            addr,
            commands,
            conns,
            _thread: thread,
        })
    }

    /// `rtl_tcp:` URI for this server with extra query parameters.
    pub fn uri(&self, query: &str) -> String {
        if query.is_empty() {
            format!("rtl_tcp:{}", self.addr)
        } else {
            format!("rtl_tcp:{}?{query}", self.addr)
        }
    }

    pub fn commands(&self) -> Vec<(u8, u32)> {
        self.commands.lock().unwrap().clone()
    }

    pub fn connections(&self) -> usize {
        *self.conns.lock().unwrap()
    }

    /// Waits until at least `n` commands were received (or the timeout passes).
    pub fn wait_for_commands(&self, n: usize, timeout: Duration) -> Vec<(u8, u32)> {
        let end = Instant::now() + timeout;
        loop {
            let c = self.commands();
            if c.len() >= n || Instant::now() > end {
                return c;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn serve(mut sock: TcpStream, cfg: &FakeRtlTcpConfig, cmds: Arc<Mutex<Vec<(u8, u32)>>>) {
    if let Ok(mut rd) = sock.try_clone() {
        std::thread::spawn(move || {
            let mut b = [0u8; 5];
            while rd.read_exact(&mut b).is_ok() {
                cmds.lock()
                    .unwrap()
                    .push((b[0], u32::from_be_bytes([b[1], b[2], b[3], b[4]])));
            }
        });
    }
    if sock.write_all(&cfg.header).is_err() || sock.write_all(&cfg.payload).is_err() {
        return;
    }
    let _ = sock.flush();
    match cfg.after {
        AfterPayload::Close => {
            // Give the client a moment to send its commands before closing.
            std::thread::sleep(Duration::from_millis(50));
            let _ = sock.shutdown(std::net::Shutdown::Write);
        }
        AfterPayload::Stall(d) => {
            std::thread::sleep(d);
            let _ = sock.shutdown(std::net::Shutdown::Write);
        }
    }
}
