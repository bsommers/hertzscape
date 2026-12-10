//! S-04: JSON control messages sent by WebSocket clients.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &str| {
    let _ = sa_proto::parse_client(data);
});
