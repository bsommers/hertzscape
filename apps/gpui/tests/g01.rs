//! G-01 (system): the GPUI app's data path and view models run end to end with no window.
//! `hertzscape-gpui --source gen:chirp --frames 300 --headless-check`

use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_hertzscape-gpui"))
}

#[test]
fn g01_headless_check_chirp_300_frames() {
    let out = bin()
        .args([
            "--source",
            "gen:chirp",
            "--frames",
            "300",
            "--headless-check",
        ])
        .output()
        .expect("run hertzscape-gpui");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("G-01 headless ok: 300 power frames"),
        "{stdout}"
    );
    for k in ["PowerDb", "BandsDb", "Peaks", "TimeSamples"] {
        assert!(stdout.contains(k), "missing {k}: {stdout}");
    }
}

#[test]
fn g01_headless_check_iq_source_feeds_constellation() {
    let out = bin()
        .args([
            "--source",
            "gen:qpsk?iq=1&fs=96000&f=0",
            "--frames",
            "60",
            "--headless-check",
        ])
        .output()
        .expect("run hertzscape-gpui");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("IqPoints"), "{stdout}");
}

#[test]
fn g01_bad_source_fails_cleanly() {
    let out = bin()
        .args(["--source", "nope:x", "--headless-check"])
        .output()
        .expect("run hertzscape-gpui");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("G-01 FAILED"));
}

#[test]
fn g01_usage_errors_exit_2() {
    let out = bin().args(["--fft", "1000"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = bin().arg("--help").output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("--headless-check"));
}

// cap:zoom (T14): `--zoom` runs the zoomed data path end to end, and the peak
// readout shows sub-Hz digits because the zoomed bin step (2 kHz / 4096) is < 1 Hz.
#[test]
fn g01_headless_check_zoom_sub_hz_readout() {
    let out = bin()
        .args([
            "--source",
            "gen:sine?f=1000",
            "--zoom",
            "1k:2k",
            "--frames",
            "20",
            "--headless-check",
        ])
        .output()
        .expect("run hertzscape-gpui");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("1.0000 kHz"), "{stdout}");
    // keyboard: z / shift-z step the zoom
    use hertzscape_gpui::keymap::{Action, map_key};
    assert_eq!(map_key("z", false, false), Some(Action::ZoomIn));
    assert_eq!(map_key("z", true, false), Some(Action::ZoomOut));
}
