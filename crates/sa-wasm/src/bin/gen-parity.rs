//! Writes `tests/fixtures/parity/*.json` (D-11 expected PowerDb output from native sa-dsp).
//! Usage: `cargo run -p sa-wasm --bin gen-parity [-- <out_dir>]`

use std::path::PathBuf;

fn main() {
    let dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/parity")
        });
    std::fs::create_dir_all(&dir).expect("create output dir");
    for c in sa_wasm::parity::cases() {
        let fx = sa_wasm::parity::run_case(&c).expect("run parity case");
        let path = dir.join(format!("{}.json", c.name));
        let mut text = serde_json::to_string(&fx).expect("serialize");
        text.push('\n');
        std::fs::write(&path, text).expect("write fixture");
        println!("{} ({} frames)", path.display(), fx.frames.len());
    }
}
