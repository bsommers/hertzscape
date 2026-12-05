//! A-01: audio device enumeration is safe to call from many threads at once.
//!
//! ALSA's device-name hints and PCM plugin loading (pulse, jack, dsnoop) share global state and
//! are not thread-safe. Concurrent `list_sources()` calls, as made by parallel tests or by
//! simultaneous REST/WebSocket clients asking the hub for its sources, used to deadlock.
#![cfg(feature = "audio")]

use std::sync::mpsc;
use std::time::Duration;

#[test]
fn a01_concurrent_list_sources_does_not_hang() {
    const THREADS: usize = 8;
    const ROUNDS: usize = 4;
    let (tx, rx) = mpsc::channel();
    for _ in 0..THREADS {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for _ in 0..ROUNDS {
                let n = sa_ingest::list_sources().len();
                tx.send(n).unwrap();
            }
        });
    }
    drop(tx);
    let mut counts = Vec::new();
    for _ in 0..THREADS * ROUNDS {
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(n) => counts.push(n),
            Err(_) => panic!(
                "list_sources() deadlocked: {} of {} calls returned within 60 s",
                counts.len(),
                THREADS * ROUNDS
            ),
        }
    }
    // Generator presets are always listed; the device count may vary but never empties the list.
    assert!(counts.iter().all(|&n| n > 0));
}
