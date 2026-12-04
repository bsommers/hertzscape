//! Network sources: raw `tcp:` sample streams and `rtl_tcp:` dongle servers.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use sa_core::{Block, Source, SourceError, SourceInfo, SourceKind};

use crate::raw::{EofMode, RawSource, SampleFormat, Stream};
use crate::{MAX_BLOCK_SAMPLES, map_io, t0_ns, uri::Uri};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const BACKOFF_MIN: Duration = Duration::from_millis(100);
const BACKOFF_MAX: Duration = Duration::from_secs(5);

fn timeout_param(u: &mut Uri) -> Result<Duration, SourceError> {
    match u.u64("timeout_ms")? {
        None => Ok(DEFAULT_TIMEOUT),
        Some(0) => Err(SourceError::Malformed("timeout_ms must be > 0".into())),
        Some(ms) => Ok(Duration::from_millis(ms.min(600_000))),
    }
}

fn connect(addr: &str, timeout: Duration) -> Result<TcpStream, SourceError> {
    let addrs: Vec<SocketAddr> = addr
        .to_socket_addrs()
        .map_err(|e| SourceError::Malformed(format!("bad address {addr:?}: {e}")))?
        .collect();
    let mut last = SourceError::Malformed(format!("address {addr:?} resolved to nothing"));
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => {
                s.set_read_timeout(Some(timeout))?;
                s.set_write_timeout(Some(timeout))?;
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => {
                last = match e.kind() {
                    io::ErrorKind::ConnectionRefused => SourceError::Disconnected,
                    _ => map_io(e),
                }
            }
        }
    }
    Err(last)
}

/// `tcp:host:port?fmt=&fs=&fc=&ch=&timeout_ms=` — a raw interleaved sample stream.
pub fn open_tcp(u: &mut Uri) -> Result<RawSource, SourceError> {
    let fmt = SampleFormat::parse(&u.str("fmt").unwrap_or_else(|| "cu8".into()))?;
    let fs = u.sample_rate("fs", None)?;
    let fc = u.f64("fc")?.unwrap_or(0.0);
    let ch = crate::channels_param(u, fmt)?;
    let timeout = timeout_param(u)?;
    u.finish()?;
    let s = connect(&u.target, timeout)?;
    let info = SourceInfo {
        id: format!("tcp:{}", u.target),
        kind: SourceKind::Tcp,
        sample_rate: fs,
        center_hz: fc,
        channels: ch,
        complex: fmt.is_complex(),
        seekable: false,
        duration_s: None,
    };
    Ok(RawSource::new(
        Box::new(Stream(s)),
        fmt,
        ch,
        info,
        EofMode::Disconnect,
        false,
    ))
}

/// rtl_tcp command opcodes.
pub mod cmd {
    pub const SET_FREQ: u8 = 0x01;
    pub const SET_SAMPLE_RATE: u8 = 0x02;
    pub const SET_GAIN_MODE: u8 = 0x03;
    pub const SET_GAIN: u8 = 0x04;
}

/// Encodes one 5-byte rtl_tcp command (opcode + big-endian u32).
pub fn encode_cmd(op: u8, param: u32) -> [u8; 5] {
    let p = param.to_be_bytes();
    [op, p[0], p[1], p[2], p[3]]
}

/// The 12-byte dongle header: "RTL0", tuner type, gain count (big-endian).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DongleInfo {
    pub tuner_type: u32,
    pub gain_count: u32,
}

pub fn parse_dongle_header(h: &[u8; 12]) -> Result<DongleInfo, SourceError> {
    if &h[0..4] != b"RTL0" {
        return Err(SourceError::Malformed(format!(
            "rtl_tcp: bad magic {:?}",
            String::from_utf8_lossy(&h[0..4])
        )));
    }
    Ok(DongleInfo {
        tuner_type: u32::from_be_bytes([h[4], h[5], h[6], h[7]]),
        gain_count: u32::from_be_bytes([h[8], h[9], h[10], h[11]]),
    })
}

/// `rtl_tcp:host:port?fc=&fs=&gain=auto|<dB>&timeout_ms=`.
///
/// Streams cu8 IQ as centered `Complex32`. A read timeout yields `Timeout` and EOF yields
/// `Disconnected`; either drops the connection, and the next `read` reconnects with
/// exponential backoff (100 ms .. 5 s), resending the tuning commands.
pub struct RtlTcpSource {
    addr: String,
    fc: u32,
    fs: u32,
    /// Tenths of a dB; `None` = automatic gain.
    gain: Option<u32>,
    timeout: Duration,
    conn: Option<TcpStream>,
    dongle: Option<DongleInfo>,
    info: SourceInfo,
    carry: Option<u8>,
    seq: u64,
    pos: u64,
    backoff: Duration,
    next_attempt: Instant,
    reconnects: u64,
}

impl RtlTcpSource {
    pub fn from_uri(u: &mut Uri) -> Result<Self, SourceError> {
        let fc = u.f64("fc")?.unwrap_or(100e6);
        let fs = u.sample_rate("fs", Some(2.048e6))?;
        let gain = match u.str("gain").as_deref() {
            None | Some("auto") => None,
            Some(g) => {
                let db = crate::uri::parse_num(g)
                    .filter(|d| (0.0..=100.0).contains(d))
                    .ok_or_else(|| SourceError::Malformed(format!("rtl_tcp: gain={g:?}")))?;
                Some((db * 10.0).round() as u32)
            }
        };
        let timeout = timeout_param(u)?;
        u.finish()?;
        if !(0.0..=u32::MAX as f64).contains(&fc) {
            return Err(SourceError::Malformed(format!(
                "rtl_tcp: fc={fc} out of range"
            )));
        }
        let mut s = Self {
            addr: u.target.clone(),
            fc: fc.round() as u32,
            fs: fs.round() as u32,
            gain,
            timeout,
            conn: None,
            dongle: None,
            info: SourceInfo {
                id: format!("rtl_tcp:{}", u.target),
                kind: SourceKind::RtlTcp,
                sample_rate: fs,
                center_hz: fc,
                channels: 1,
                complex: true,
                seekable: false,
                duration_s: None,
            },
            carry: None,
            seq: 0,
            pos: 0,
            backoff: BACKOFF_MIN,
            next_attempt: Instant::now(),
            reconnects: 0,
        };
        s.connect()?;
        Ok(s)
    }

    pub fn dongle(&self) -> Option<DongleInfo> {
        self.dongle
    }

    /// Successful reconnections after the initial connect.
    pub fn reconnects(&self) -> u64 {
        self.reconnects
    }

    pub fn is_connected(&self) -> bool {
        self.conn.is_some()
    }

    fn connect(&mut self) -> Result<(), SourceError> {
        let mut s = connect(&self.addr, self.timeout)?;
        let mut h = [0u8; 12];
        s.read_exact(&mut h).map_err(map_io)?;
        self.dongle = Some(parse_dongle_header(&h)?);
        let mut cmds = Vec::with_capacity(20);
        cmds.extend(encode_cmd(cmd::SET_SAMPLE_RATE, self.fs));
        cmds.extend(encode_cmd(cmd::SET_FREQ, self.fc));
        cmds.extend(encode_cmd(cmd::SET_GAIN_MODE, self.gain.is_some() as u32));
        if let Some(g) = self.gain {
            cmds.extend(encode_cmd(cmd::SET_GAIN, g));
        }
        s.write_all(&cmds).map_err(map_io)?;
        self.conn = Some(s);
        self.carry = None;
        self.backoff = BACKOFF_MIN;
        Ok(())
    }

    /// Re-tunes a live connection.
    pub fn set_frequency(&mut self, fc_hz: u32) -> Result<(), SourceError> {
        self.fc = fc_hz;
        self.info.center_hz = fc_hz as f64;
        self.send(cmd::SET_FREQ, fc_hz)
    }

    fn send(&mut self, op: u8, param: u32) -> Result<(), SourceError> {
        match self.conn.as_mut() {
            Some(c) => c.write_all(&encode_cmd(op, param)).map_err(map_io),
            None => Err(SourceError::Disconnected),
        }
    }

    fn drop_conn(&mut self) {
        self.conn = None;
        self.carry = None;
        self.next_attempt = Instant::now() + self.backoff;
    }

    fn reconnect(&mut self) -> Result<(), SourceError> {
        let now = Instant::now();
        if self.next_attempt > now {
            std::thread::sleep(self.next_attempt - now);
        }
        match self.connect() {
            Ok(()) => {
                self.reconnects += 1;
                Ok(())
            }
            Err(e) => {
                self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
                self.next_attempt = Instant::now() + self.backoff;
                Err(e)
            }
        }
    }
}

impl Source for RtlTcpSource {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    fn read(&mut self, max_samples: usize) -> Result<Option<Block>, SourceError> {
        if self.conn.is_none() {
            self.reconnect()?;
        }
        let want = max_samples.clamp(1, MAX_BLOCK_SAMPLES) * 2;
        let mut buf = vec![0u8; want];
        let mut filled = 0;
        if let Some(b) = self.carry.take() {
            buf[0] = b;
            filled = 1;
        }
        let conn = self.conn.as_mut().expect("connected above");
        while filled < 2 {
            match conn.read(&mut buf[filled..]) {
                Ok(0) => {
                    self.drop_conn();
                    return Err(SourceError::Disconnected);
                }
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.drop_conn();
                    return Err(map_io(e));
                }
            }
        }
        let whole = filled & !1;
        if whole < filled {
            self.carry = Some(buf[whole]);
        }
        let samples = SampleFormat::Cu8.decode(&buf[..whole], 1);
        let n = (whole / 2) as u64;
        let block = Block {
            seq: self.seq,
            t0_ns: t0_ns(self.pos, self.info.sample_rate),
            sample_rate: self.info.sample_rate,
            center_hz: self.info.center_hz,
            samples,
        };
        self.seq += 1;
        self.pos += n;
        Ok(Some(block))
    }
}
