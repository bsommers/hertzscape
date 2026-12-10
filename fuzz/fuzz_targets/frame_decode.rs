//! P-02: the `GLF1` frame decoder takes bytes from the network.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = sa_proto::decode(data);
    let _ = sa_proto::decode_ext(data);
});
