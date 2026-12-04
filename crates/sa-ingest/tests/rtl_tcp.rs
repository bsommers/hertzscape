mod common;

use std::io::Write;
use std::net::TcpListener;
use std::time::{Duration, Instant};

use sa_core::Complex32;
use sa_ingest::net::{RtlTcpSource, cmd};
use sa_ingest::testutil::{AfterPayload, FakeRtlTcp, FakeRtlTcpConfig};
use sa_ingest::uri::Uri;
use sa_ingest::{Samples, Source, SourceError, SourceKind, open_source};

fn collect_until_err(s: &mut dyn Source, want: usize) -> (Vec<Complex32>, Option<SourceError>) {
    let mut v = Vec::new();
    let mut last_seq = None;
    while v.len() < want {
        match s.read(4096) {
            Ok(Some(b)) => {
                if let Some(p) = last_seq {
                    assert_eq!(b.seq, p + 1);
                }
                last_seq = Some(b.seq);
                match b.samples {
                    Samples::Complex(z) => v.extend(z),
                    _ => panic!("rtl_tcp must be complex"),
                }
            }
            Ok(None) => break,
            Err(e) => return (v, Some(e)),
        }
    }
    (v, None)
}

fn payload(n: usize) -> Vec<u8> {
    (0..n * 2).map(|i| (i * 7 % 256) as u8).collect()
}

#[test]
fn i10_rtl_tcp_header_commands_and_samples() {
    let srv = FakeRtlTcp::start(FakeRtlTcpConfig {
        payload: payload(3000),
        after: AfterPayload::Stall(Duration::from_secs(3)),
        ..Default::default()
    })
    .unwrap();
    let mut s =
        RtlTcpSource::from_uri(&mut Uri::parse(&srv.uri("fc=100e6&fs=2.4e6&gain=20.7")).unwrap())
            .unwrap();
    let d = s.dongle().unwrap();
    assert_eq!((d.tuner_type, d.gain_count), (5, 29));
    let info = s.info().clone();
    assert_eq!(info.kind, SourceKind::RtlTcp);
    assert_eq!(
        (info.sample_rate, info.center_hz, info.complex),
        (2.4e6, 100e6, true)
    );

    let (z, err) = collect_until_err(&mut s, 3000);
    assert!(err.is_none(), "{err:?}");
    let p = payload(3000);
    for (i, c) in z.iter().enumerate() {
        assert_eq!(c.re, (p[2 * i] as f32 - 127.5) / 127.5);
        assert_eq!(c.im, (p[2 * i + 1] as f32 - 127.5) / 127.5);
    }
    let cmds = srv.wait_for_commands(4, Duration::from_secs(2));
    assert!(
        cmds.contains(&(cmd::SET_SAMPLE_RATE, 2_400_000)),
        "{cmds:?}"
    );
    assert!(cmds.contains(&(cmd::SET_FREQ, 100_000_000)), "{cmds:?}");
    assert!(cmds.contains(&(cmd::SET_GAIN_MODE, 1)), "{cmds:?}");
    assert!(cmds.contains(&(cmd::SET_GAIN, 207)), "{cmds:?}");

    s.set_frequency(433_920_000).unwrap();
    let cmds = srv.wait_for_commands(5, Duration::from_secs(2));
    assert_eq!(cmds.last(), Some(&(cmd::SET_FREQ, 433_920_000)));
    assert_eq!(s.info().center_hz, 433.92e6);
}

#[test]
fn i10_rtl_tcp_auto_gain_via_open_source() {
    let srv = FakeRtlTcp::start(FakeRtlTcpConfig {
        payload: payload(10),
        after: AfterPayload::Stall(Duration::from_secs(2)),
        ..Default::default()
    })
    .unwrap();
    let mut s = open_source(&srv.uri("fc=433.92M&fs=1.024M&gain=auto")).unwrap();
    let (z, _) = collect_until_err(s.as_mut(), 10);
    assert_eq!(z.len(), 10);
    let cmds = srv.wait_for_commands(3, Duration::from_secs(2));
    assert!(cmds.contains(&(cmd::SET_GAIN_MODE, 0)));
    assert!(cmds.contains(&(cmd::SET_FREQ, 433_920_000)));
    assert!(!cmds.iter().any(|c| c.0 == cmd::SET_GAIN));
}

#[test]
fn i10_rtl_tcp_bad_magic() {
    let srv = FakeRtlTcp::start(FakeRtlTcpConfig {
        header: b"HTTP/1.1 200".to_vec(),
        ..Default::default()
    })
    .unwrap();
    assert!(matches!(
        open_source(&srv.uri("")),
        Err(SourceError::Malformed(_))
    ));
}

#[test]
fn i10_rtl_tcp_short_header_disconnects() {
    let srv = FakeRtlTcp::start(FakeRtlTcpConfig {
        header: b"RTL0".to_vec(),
        ..Default::default()
    })
    .unwrap();
    assert!(matches!(
        open_source(&srv.uri("")),
        Err(SourceError::Disconnected)
    ));
}

#[test]
fn i11_rtl_tcp_close_mid_stream_then_reconnect() {
    // Odd byte count: the trailing half-sample is discarded, never mis-paired.
    let mut p = payload(500);
    p.push(42);
    let srv = FakeRtlTcp::start(FakeRtlTcpConfig {
        payload: p,
        after: AfterPayload::Close,
        max_conns: 2,
        ..Default::default()
    })
    .unwrap();
    let mut s =
        RtlTcpSource::from_uri(&mut Uri::parse(&srv.uri("timeout_ms=2000")).unwrap()).unwrap();
    let (z, err) = collect_until_err(&mut s, usize::MAX);
    assert_eq!(z.len(), 500);
    assert!(matches!(err, Some(SourceError::Disconnected)), "{err:?}");
    assert!(!s.is_connected());
    // Next read reconnects (after backoff) and streams again.
    let b = s.read(4096).expect("reconnect").expect("block");
    assert!(b.samples.frames() > 0);
    assert_eq!(s.reconnects(), 1);
    assert_eq!(srv.connections(), 2);
    // Server is gone now: reconnect fails with an error, not a panic.
    let (_, err) = collect_until_err(&mut s, usize::MAX);
    assert!(err.is_some());
    let e = s.read(16).unwrap_err();
    assert!(
        matches!(
            e,
            SourceError::Disconnected | SourceError::Timeout | SourceError::Io(_)
        ),
        "{e:?}"
    );
}

#[test]
fn i11_rtl_tcp_stall_times_out() {
    let srv = FakeRtlTcp::start(FakeRtlTcpConfig {
        payload: payload(100),
        after: AfterPayload::Stall(Duration::from_secs(5)),
        ..Default::default()
    })
    .unwrap();
    let mut s = open_source(&srv.uri("timeout_ms=300")).unwrap();
    let t = Instant::now();
    let (z, err) = collect_until_err(s.as_mut(), usize::MAX);
    assert_eq!(z.len(), 100);
    assert!(matches!(err, Some(SourceError::Timeout)), "{err:?}");
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
}

#[test]
fn i11_rtl_tcp_connection_refused() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    drop(l);
    let r = open_source(&format!("rtl_tcp:{addr}?timeout_ms=500"));
    assert!(
        matches!(r, Err(SourceError::Disconnected | SourceError::Timeout)),
        "{:?}",
        r.err()
    );
    assert!(matches!(
        open_source("rtl_tcp:not a host?fs=1M"),
        Err(SourceError::Malformed(_))
    ));
    assert!(matches!(
        open_source("rtl_tcp:127.0.0.1:1?gain=500"),
        Err(SourceError::Malformed(_))
    ));
}

#[test]
fn raw_tcp_stream_then_disconnect() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let t = std::thread::spawn(move || {
        let (mut c, _) = l.accept().unwrap();
        let mut b = Vec::new();
        for i in 0..1000i16 {
            b.extend((i * 16).to_le_bytes());
            b.extend((-i * 16).to_le_bytes());
        }
        b.push(9); // partial sample
        c.write_all(&b).unwrap();
    });
    let mut s = open_source(&format!(
        "tcp:{addr}?fmt=cs16&fs=48000&fc=1e6&timeout_ms=2000"
    ))
    .unwrap();
    assert_eq!(s.info().kind, SourceKind::Tcp);
    let (z, err) = collect_until_err(s.as_mut(), usize::MAX);
    t.join().unwrap();
    assert_eq!(z.len(), 1000);
    assert_eq!(z[10], Complex32::new(160.0 / 32768.0, -160.0 / 32768.0));
    assert!(matches!(err, Some(SourceError::Disconnected)), "{err:?}");
}
