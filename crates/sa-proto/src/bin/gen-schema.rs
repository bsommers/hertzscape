//! Writes the control-channel JSON Schema. Usage: gen-schema <out.json> (or `-` for stdout).
fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| {
        eprintln!("usage: gen-schema <out.json|->");
        std::process::exit(2);
    });
    let s = sa_proto::control_schema_json();
    if out == "-" {
        print!("{s}");
    } else if let Err(e) = std::fs::write(&out, s) {
        eprintln!("gen-schema: {out}: {e}");
        std::process::exit(1);
    }
}
