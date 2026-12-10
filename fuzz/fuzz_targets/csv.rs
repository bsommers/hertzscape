//! I-05: CSV input, with the column chosen by index and by header name.
#![no_main]
use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use sa_ingest::Source;
use sa_ingest::csv::{ColSpec, CsvSource};

fuzz_target!(|input: (u8, &[u8])| {
    let (col, data) = input;
    for spec in [
        ColSpec::Index(usize::from(col % 4)),
        ColSpec::Name("a".into()),
    ] {
        let r = Box::new(Cursor::new(data.to_vec()));
        let Ok(mut s) = CsvSource::new(r, &[spec], 10.0, "fuzz".into()) else {
            continue;
        };
        for _ in 0..10_000 {
            match s.read(257) {
                Ok(Some(b)) => assert!(b.samples.frames() <= 257),
                Ok(None) | Err(_) => break,
            }
        }
    }
});
