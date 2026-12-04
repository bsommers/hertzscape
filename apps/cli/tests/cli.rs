//! CLI tests: S-03, I-12, pipeline D2 golden, exports, exit codes.

use std::path::PathBuf;

use assert_cmd::Command;

fn bin() -> Command {
    let mut c = Command::cargo_bin("hertzscape").unwrap();
    c.env_remove("HERTZSCAPE_TOKEN");
    c
}

fn tmp(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("hertzscape-cli");
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

#[test]
fn s03_non_loopback_bind_without_token_refused() {
    let out = bin()
        .args(["serve", "--bind", "0.0.0.0", "--port", "0"])
        .timeout(std::time::Duration::from_secs(20))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("--token") && err.contains("--insecure-lan"),
        "{err}"
    );
}

// cap:open-source
// cap:export
#[test]
fn i12_analyze_stdin_pipe_peak_at_1khz() {
    // 1 s of a 1 kHz sine, f32le at 48 kHz, piped on stdin.
    let mut bytes = Vec::with_capacity(48_000 * 4);
    for i in 0..48_000 {
        let x = (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48_000.0).sin() as f32 * 0.5;
        bytes.extend_from_slice(&x.to_le_bytes());
    }
    let json = tmp("i12.json");
    let csv = tmp("i12.csv");
    bin()
        .args(["analyze", "stdin:f32le?fs=48000", "--json"])
        .arg(&json)
        .arg("--csv")
        .arg(&csv)
        .write_stdin(bytes)
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
    assert_eq!(v["samples"], 48_000);
    let s = &v["streams"][0];
    let peak = s["peak_hz"].as_f64().unwrap();
    let step = s["f_step_hz"].as_f64().unwrap();
    assert!(
        (peak - 1000.0).abs() < step / 2.0,
        "peak {peak} Hz (bin {step} Hz)"
    );
    assert!(s["peak_db"].as_f64().unwrap() > -10.0);
    let csv = std::fs::read_to_string(&csv).unwrap();
    assert!(csv.starts_with("stream_id,f_hz,last_db,max_hold_db\n"));
    assert_eq!(csv.lines().count(), 1 + 2049);
}

// cap:zoom cap:configure — `--zoom CENTER:SPAN` (T14) narrows the bins to span/fft_size.
#[test]
fn analyze_zoom_resolves_bins_below_1hz() {
    let mut bytes = Vec::with_capacity(96_000 * 4);
    for i in 0..96_000 {
        let x = (2.0 * std::f64::consts::PI * 1000.25 * i as f64 / 48_000.0).sin() as f32 * 0.5;
        bytes.extend_from_slice(&x.to_le_bytes());
    }
    let json = tmp("zoom.json");
    bin()
        .args([
            "analyze",
            "stdin:f32le?fs=48000",
            "--fft",
            "1024",
            "--zoom",
            "1k:1k",
        ])
        .arg("--json")
        .arg(&json)
        .write_stdin(bytes)
        .assert()
        .success();
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
    let s = &v["streams"][0];
    let step = s["f_step_hz"].as_f64().unwrap();
    assert!((step - 1000.0 / 1024.0).abs() < 1e-9, "f_step_hz {step}");
    let peak = s["peak_hz"].as_f64().unwrap();
    assert!((peak - 1000.25).abs() < 0.3, "peak {peak}");
    // out-of-band centre and span 0 are usage errors (Z-04)
    for z in ["30k:1k", "1k:0", "1k"] {
        let out = bin()
            .args([
                "analyze",
                "gen:sine?f=1000",
                "--seconds",
                "0.1",
                "--zoom",
                z,
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "--zoom {z}");
    }
}

#[cfg(not(feature = "render"))]
#[test]
fn analyze_png_reports_missing_renderer() {
    let out = bin()
        .args(["analyze", "gen:sine?f=1000", "--png"])
        .arg(tmp("x.png"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no renderer"));
}

#[test]
fn analyze_usage_and_runtime_exit_codes() {
    let out = bin()
        .args(["analyze", "gen:sine", "--fft", "1000"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin()
        .args(["analyze", "file:/nonexistent/x.wav"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let out = bin().args(["bogus"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

// cap:pipeline-d2
#[test]
fn pipeline_emit_d2_golden() {
    let out = bin()
        .args([
            "pipeline",
            "--emit",
            "d2",
            "--source",
            "gen:sine?f=1000",
            "--source",
            "gen:qpsk?iq=1&fs=2400000&fc=100000000&f=100000",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/pipeline.d2");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&golden, &text).unwrap();
    }
    let want = std::fs::read_to_string(&golden).expect("golden exists (UPDATE_GOLDEN=1 to create)");
    assert_eq!(
        text, want,
        "D2 output drifted from tests/golden/pipeline.d2"
    );
    assert!(text.contains("Hertzscape pipeline"));
}

/// Renders the golden D2 with the real `d2` CLI when it is installed (local machines).
#[test]
fn pipeline_svg_renders_with_d2_when_available() {
    let has_d2 = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join("d2").is_file()))
        .unwrap_or(false);
    let svg = tmp("pipeline.svg");
    let _ = std::fs::remove_file(&svg);
    let out = bin()
        .args([
            "pipeline",
            "--emit",
            "d2",
            "--source",
            "gen:sine?f=1000",
            "--svg",
        ])
        .arg(&svg)
        .output()
        .unwrap();
    if has_d2 {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let s = std::fs::read_to_string(&svg).unwrap();
        assert!(s.contains("<svg"));
    } else {
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains("d2"));
    }
}

#[test]
fn schema_matches_proto() {
    let out = bin().arg("schema").output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        sa_proto::control_schema_json()
    );
}

// cap:list-sources
#[test]
fn sources_lists_presets() {
    let out = bin().arg("sources").output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("gen:sine"));
}

// cap:record
#[test]
fn record_wav_and_cf32() {
    let wav = tmp("rec.wav");
    bin()
        .args(["record", "gen:sine?f=1000", "--seconds", "0.1", "--out"])
        .arg(&wav)
        .assert()
        .success();
    let b = std::fs::read(&wav).unwrap();
    assert_eq!(&b[0..4], b"RIFF");
    assert_eq!(b.len(), 44 + 4800 * 4);
    // Read back through the ingest layer.
    let mut s = sa_ingest::open_source(&format!("file:{}", wav.display())).unwrap();
    assert_eq!(s.info().sample_rate, 48_000.0);
    assert!(s.read(10_000).unwrap().is_some());

    let cf = tmp("rec.cf32");
    bin()
        .args([
            "record",
            "gen:sine?f=1000&iq=1&fs=96000",
            "--seconds",
            "0.05",
            "--out",
        ])
        .arg(&cf)
        .assert()
        .success();
    assert_eq!(std::fs::metadata(&cf).unwrap().len(), 4800 * 8);

    let out = bin()
        .args(["record", "gen:sine", "--seconds", "1", "--out"])
        .arg(tmp("x.mp3"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// `analyze --png` renders through sa-render (software adapter for stability). Skips when the
/// machine has no Vulkan/GL adapter at all (e.g. a headless build host): the CLI says so explicitly.
// cap:views
// cap:export
#[test]
fn analyze_png_renders_each_view() {
    let dir = std::env::temp_dir().join(format!("hz-png-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for view in ["mesh3d", "waterfall", "spectrum", "strip"] {
        let out = dir.join(format!("{view}.png"));
        let o = assert_cmd::Command::cargo_bin("hertzscape")
            .unwrap()
            .args([
                "analyze",
                "gen:chirp?fs=48000",
                "--seconds",
                "2",
                "--software",
            ])
            .args([
                "--png",
                out.to_str().unwrap(),
                "--view",
                view,
                "--png-size",
                "320x180",
            ])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        if !o.status.success() && err.contains("no GPU adapter") {
            eprintln!("skipping: {err}");
            return;
        }
        assert!(o.status.success(), "{view}: {err}");
        let png = std::fs::read(&out).unwrap();
        assert_eq!(&png[1..4], b"PNG", "{view}: not a PNG");
        let (w, h) = (
            u32::from_be_bytes(png[16..20].try_into().unwrap()),
            u32::from_be_bytes(png[20..24].try_into().unwrap()),
        );
        assert_eq!((w, h), (320, 180), "{view}: size");
    }
    let bad = assert_cmd::Command::cargo_bin("hertzscape")
        .unwrap()
        .args(["analyze", "gen:sine", "--png", "x.png", "--png-size", "9x9"])
        .output()
        .unwrap();
    assert_eq!(
        bad.status.code(),
        Some(2),
        "bad --png-size is a usage error"
    );
}

/// `--fft/--window/--overlap` flags reach the analyzer: bin width and bin count follow the FFT
/// size, and a bad window is a usage error.
// cap:configure
#[test]
fn x01_analyze_dsp_flags_configure_analyzer() {
    let run = |fft: &str, window: &str| -> serde_json::Value {
        let json = tmp(&format!("x01-{fft}-{}.json", window.replace(':', "_")));
        bin()
            .args([
                "analyze",
                "gen:sine?f=1000",
                "--seconds",
                "0.5",
                "--fft",
                fft,
            ])
            .args(["--window", window, "--overlap", "0.25", "--json"])
            .arg(&json)
            .assert()
            .success();
        serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap()
    };
    let a = run("1024", "hann");
    let b = run("2048", "rect");
    let step = |v: &serde_json::Value| v["streams"][0]["f_step_hz"].as_f64().unwrap();
    assert!((step(&a) - 48_000.0 / 1024.0).abs() < 1e-6, "{}", step(&a));
    assert!((step(&b) - 48_000.0 / 2048.0).abs() < 1e-6, "{}", step(&b));
    assert_eq!(a["streams"][0]["last_db"].as_array().unwrap().len(), 513);
    assert_eq!(b["streams"][0]["last_db"].as_array().unwrap().len(), 1025);
    let bad = bin()
        .args(["analyze", "gen:sine", "--window", "bogus"])
        .output()
        .unwrap();
    assert_eq!(
        bad.status.code(),
        Some(2),
        "unknown window is a usage error"
    );
}
