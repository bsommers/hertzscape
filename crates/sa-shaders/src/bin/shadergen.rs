//! Validate every WGSL module with naga and emit GLSL ES 3.00 + palettes/theme JSON.
//!
//! Usage: `shadergen [--out <dir>]` (default: `<workspace>/web/src/gen`).

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut out = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/src/gen"));
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" => match args.next() {
                Some(d) => out = PathBuf::from(d),
                None => {
                    eprintln!("shadergen: --out needs a directory");
                    return ExitCode::from(2);
                }
            },
            "-h" | "--help" => {
                println!("usage: shadergen [--out <dir>]");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("shadergen: unknown argument {other}");
                return ExitCode::from(2);
            }
        }
    }
    match sa_shaders::generate::write_all(&out) {
        Ok(n) => {
            eprintln!("shadergen: {n} files -> {}", out.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("shadergen: {e}");
            ExitCode::FAILURE
        }
    }
}
