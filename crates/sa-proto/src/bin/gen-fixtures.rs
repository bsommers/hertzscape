//! Writes the golden GLF1 fixtures (`*.glf` + `*.json`). Usage: gen-fixtures <dir>
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| {
        eprintln!("usage: gen-fixtures <dir>");
        std::process::exit(2);
    }));
    let run = || -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        for (name, bytes, sidecar) in sa_proto::fixtures::golden_files() {
            std::fs::write(dir.join(format!("{name}.glf")), bytes)?;
            std::fs::write(dir.join(format!("{name}.json")), sidecar)?;
        }
        Ok(())
    };
    if let Err(e) = run() {
        eprintln!("gen-fixtures: {}: {e}", dir.display());
        std::process::exit(1);
    }
}
