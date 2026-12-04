//! CLI tests: S-03, I-12, N-01..N-06 (install layout + doctor), pipeline D2 golden, exports, exit codes.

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

/// Stereo 48 kHz WAV: 1 kHz on the left channel, 5 kHz on the right, `secs` long.
fn stereo_wav(name: &str, secs: f64) -> PathBuf {
    use sa_ingest::record::SampleWriter;
    let p = tmp(name);
    let info = sa_core::SourceInfo {
        id: "t".into(),
        kind: sa_core::SourceKind::File,
        sample_rate: 48_000.0,
        center_hz: 0.0,
        channels: 2,
        complex: false,
        seekable: false,
        duration_s: None,
    };
    let n = (secs * 48_000.0) as usize;
    let mut data = Vec::with_capacity(2 * n);
    for i in 0..n {
        let t = i as f32 / 48_000.0;
        // Amplitude ramps with time so --start/--end windows are distinguishable.
        let a = 0.1 + 0.8 * (i as f32 / n as f32);
        data.push(a * (std::f32::consts::TAU * 1000.0 * t).sin());
        data.push(a * (std::f32::consts::TAU * 5000.0 * t).sin());
    }
    let mut w = SampleWriter::create(&p, &info).unwrap();
    w.write(&sa_core::Samples::Real { channels: 2, data }, u64::MAX)
        .unwrap();
    w.finish().unwrap();
    p
}

/// `--view mesh3d:stream=N` (repeatable) binds meshes to streams; an out-of-range stream is a
/// usage error before any rendering.
// cap:multi-mesh
#[test]
fn x01_cap_multi_mesh_views_bind_streams() {
    let wav = stereo_wav("mm.wav", 0.5);
    let uri = format!("file:{}", wav.display());
    let bad = bin()
        .args(["analyze", &uri, "--png"])
        .arg(tmp("mm-bad.png"))
        .args(["--view", "mesh3d:stream=0", "--view", "mesh3d:stream=2"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2), "out-of-range stream");
    assert!(
        String::from_utf8_lossy(&bad.stderr).contains("stream=2"),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );
    let bad = bin()
        .args(["analyze", &uri, "--view", "mesh3d:s=1"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2), "malformed --view");
    // Two panes, one per stream.
    let png = tmp("mm.png");
    let o = bin()
        .args([
            "analyze",
            &uri,
            "--software",
            "--png-size",
            "320x180",
            "--png",
        ])
        .arg(&png)
        .args(["--view", "mesh3d:stream=0", "--view", "mesh3d:stream=1"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    if !o.status.success() && (err.contains("no GPU adapter") || err.contains("no renderer")) {
        eprintln!("skipping render: {err}");
        return;
    }
    assert!(o.status.success(), "{err}");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("stream 0") && out.contains("stream 1"),
        "{out}"
    );
    let b = std::fs::read(&png).unwrap();
    assert_eq!(&b[1..4], b"PNG");
}

/// `--start/--end` seek a file source and stop early; bad windows are usage errors.
// cap:transport
#[test]
fn x01_cap_transport_start_end_window() {
    let wav = stereo_wav("tr.wav", 2.0);
    let uri = format!("file:{}", wav.display());
    let run = |extra: &[&str]| -> serde_json::Value {
        let o = bin()
            .args(["analyze", &uri, "--fft", "1024", "--json", "-"])
            .args(extra)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice(&o.stdout).unwrap()
    };
    let whole = run(&[]);
    assert!((whole["seconds"].as_f64().unwrap() - 2.0).abs() < 1e-3);
    let early = run(&["--end", "0.5"]);
    assert!((early["seconds"].as_f64().unwrap() - 0.5).abs() < 1e-3);
    let late = run(&["--start", "1.5", "--end", "2"]);
    assert!((late["seconds"].as_f64().unwrap() - 0.5).abs() < 1e-3);
    // The ramp makes the late window louder: proves the seek happened.
    let pk = |v: &serde_json::Value| v["streams"][0]["peak_db"].as_f64().unwrap();
    assert!(
        pk(&late) > pk(&early) + 6.0,
        "{} vs {}",
        pk(&late),
        pk(&early)
    );
    let tail = run(&["--start", "1"]);
    assert!((tail["seconds"].as_f64().unwrap() - 1.0).abs() < 1e-3);
    for bad in [
        &["--start", "1", "--end", "0.5"][..],
        &["--start", "3"],
        &["--end", "9"],
        &["--start", "-1"],
    ] {
        let o = bin().args(["analyze", &uri]).args(bad).output().unwrap();
        assert_eq!(o.status.code(), Some(2), "{bad:?}");
    }
    // Endless generator: no duration → usage error.
    let o = bin()
        .args(["analyze", "gen:sine", "--start", "1"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    // record honours the window too.
    let out = tmp("tr-cut.wav");
    bin()
        .args(["record", &uri, "--start", "0.5", "--end", "1.5", "--out"])
        .arg(&out)
        .assert()
        .success();
    assert_eq!(std::fs::metadata(&out).unwrap().len(), 44 + 48_000 * 8);
}

// ---- N-series: install layout + doctor ----

fn fresh_dir(name: &str) -> PathBuf {
    let d = tmp(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fake_viewer(dir: &std::path::Path, marker: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("index.html"),
        format!("<!doctype html><title>{marker}</title>"),
    )
    .unwrap();
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn doctor_json(c: &mut Command) -> (Option<i32>, serde_json::Value) {
    let out = c
        .timeout(std::time::Duration::from_secs(60))
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)));
    (out.status.code(), v)
}

fn find_check<'a>(v: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no {name} check in {v}"))
}

#[test]
fn n02_doctor_json_lists_all_checks_and_env_web_dir() {
    let d = fresh_dir("n02");
    fake_viewer(&d.join("viewer"), "n02");
    let port = free_port().to_string();
    let (code, v) = doctor_json(
        bin()
            .env("HERTZSCAPE_WEB_DIR", d.join("viewer"))
            .args(["doctor", "--json", "--no-gpu", "--port", &port]),
    );
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["ok"], true);
    for name in ["web", "audio", "gpu", "d2", "sdr", "port"] {
        let c = find_check(&v, name);
        let st = c["status"].as_str().unwrap();
        assert!(["OK", "WARN", "FAIL"].contains(&st), "{c}");
        if st != "OK" {
            assert!(!c["remedy"].as_str().unwrap_or("").is_empty(), "{c}");
        }
    }
    let web = find_check(&v, "web");
    assert_eq!(web["status"], "OK");
    assert!(web["detail"].as_str().unwrap().contains("viewer"), "{web}");
    assert_eq!(find_check(&v, "port")["status"], "OK");
    if cfg!(target_os = "linux") {
        find_check(&v, "sandbox");
    }
}

#[test]
fn n03_doctor_fails_on_bad_web_env_with_remedy() {
    let d = fresh_dir("n03");
    let out = bin()
        .current_dir(&d)
        .env("HERTZSCAPE_WEB_DIR", d.join("missing"))
        .args(["doctor", "--no-gpu"])
        .timeout(std::time::Duration::from_secs(60))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    let web = text.lines().find(|l| l.contains(" web ")).unwrap();
    assert!(web.starts_with("FAIL") && web.contains("fix:"), "{text}");
    for l in text.lines() {
        assert!(
            ["OK ", "WARN", "FAIL"].iter().any(|p| l.starts_with(p)),
            "{l}"
        );
    }
    // serve refuses the same bad env as a usage error.
    let out = bin()
        .current_dir(&d)
        .env("HERTZSCAPE_WEB_DIR", d.join("missing"))
        .args(["serve", "--port", "0"])
        .timeout(std::time::Duration::from_secs(20))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn n04_doctor_busy_port_warns_but_exits_zero() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port().to_string();
    let d = fresh_dir("n04");
    fake_viewer(&d.join("v"), "n04");
    let (code, v) = doctor_json(
        bin()
            .env("HERTZSCAPE_WEB_DIR", d.join("v"))
            .args(["doctor", "--json", "--no-gpu", "--port", &port]),
    );
    assert_eq!(code, Some(0), "{v}");
    let p = find_check(&v, "port");
    assert_eq!(p["status"], "WARN", "{p}");
    assert!(p["remedy"].as_str().unwrap().contains("--port"));
    drop(l);
}

#[test]
fn n05_installed_layout_serve_finds_viewer_without_web_dir() {
    use std::io::{BufRead, Read, Write};
    let d = fresh_dir("n05");
    let bin_dir = d.join("prefix/bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let exe = bin_dir.join("hertzscape");
    std::fs::copy(assert_cmd::cargo::cargo_bin("hertzscape"), &exe).unwrap();
    fake_viewer(
        &d.join("prefix/share/hertzscape/web"),
        "n05-installed-viewer",
    );
    let cwd = d.join("elsewhere");
    std::fs::create_dir_all(&cwd).unwrap();
    let xdg = d.join("xdg-empty");
    std::fs::create_dir_all(&xdg).unwrap();
    let run = |args: &[&str]| {
        let mut c = std::process::Command::new(&exe);
        c.current_dir(&cwd)
            .env_remove("HERTZSCAPE_WEB_DIR")
            .env_remove("HERTZSCAPE_TOKEN")
            .env("XDG_DATA_HOME", &xdg)
            .args(args);
        c
    };
    let out = run(&["doctor", "--json", "--no-gpu", "--port", "0"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let web = find_check(&v, "web");
    assert_eq!(web["status"], "OK", "{v}");
    assert!(
        web["detail"].as_str().unwrap().contains("install prefix"),
        "{web}"
    );

    let mut child = run(&["serve", "--port", "0"])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut err = std::io::BufReader::new(child.stderr.take().unwrap());
    let mut addr = None;
    let mut log = String::new();
    for _ in 0..20 {
        let mut line = String::new();
        if err.read_line(&mut line).unwrap() == 0 {
            break;
        }
        log.push_str(&line);
        if let Some(rest) = line.split("serving http://").nth(1) {
            addr = rest.split('/').next().map(str::to_string);
            break;
        }
    }
    let addr = addr.unwrap_or_else(|| {
        let _ = child.kill();
        panic!("serve did not start: {log}")
    });
    assert!(log.contains("via install prefix"), "{log}");
    let mut s = std::net::TcpStream::connect(&addr).unwrap();
    write!(
        s,
        "GET / HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut body = String::new();
    s.read_to_string(&mut body).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(body.starts_with("HTTP/1.1 200"), "{body}");
    assert!(body.contains("n05-installed-viewer"), "{body}");
}

#[test]
fn n06_doctor_text_includes_gpu_probe_line() {
    let d = fresh_dir("n06");
    fake_viewer(&d.join("v"), "n06");
    let out = bin()
        .env("HERTZSCAPE_WEB_DIR", d.join("v"))
        .args(["doctor", "--port", "0"])
        .timeout(std::time::Duration::from_secs(90))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    let gpu = text.lines().find(|l| l.contains(" gpu ")).unwrap();
    assert!(gpu.starts_with("OK") || gpu.starts_with("WARN"), "{gpu}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("Next steps:"));
}
