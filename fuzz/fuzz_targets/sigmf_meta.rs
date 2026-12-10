//! I-09: SigMF metadata. An accepted file must have a usable sample rate.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(m) = sa_ingest::sigmf::parse_meta(data) {
        assert!(m.sample_rate > 0.0 && m.sample_rate.is_finite());
    }
});
