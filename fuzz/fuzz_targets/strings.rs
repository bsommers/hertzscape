//! Small text and header parsers: source URIs, frequencies, zoom bands, the rtl_tcp greeting.
//! Parsing only: nothing here opens a file or a socket.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Some(h) = data.first_chunk::<12>() {
        let _ = sa_ingest::net::parse_dongle_header(h);
    }
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let _ = sa_ingest::uri::Uri::parse(s);
    let _ = sa_ingest::uri::parse_num(s);
    let _ = sa_core::parse_hz(s);
    let _ = sa_core::Zoom::parse(s);
});
