//! I-03: WAV and FLAC images, including headers that lie about their lengths.
#![no_main]
use libfuzzer_sys::fuzz_target;
use sa_ingest::Source;
use sa_ingest::file::FileSource;

// libFuzzer aborts on every panic, but `FileSource` catches decoder panics and returns an error.
// Let panics raised inside symphonia unwind to that guard; a panic in our own code still aborts.
fn allow_decoder_panics() {
    let abort = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !info
            .location()
            .is_some_and(|l| l.file().contains("symphonia"))
        {
            abort(info);
        }
    }));
}

fuzz_target!(init: allow_decoder_panics(), |data: &[u8]| {
    let Ok(mut s) = FileSource::from_bytes(data.to_vec()) else {
        return;
    };
    for _ in 0..10_000 {
        match s.read(257) {
            Ok(Some(b)) => assert!(b.samples.frames() <= 257),
            Ok(None) | Err(_) => break,
        }
    }
});
