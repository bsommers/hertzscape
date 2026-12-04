//! C-01: the native client runs its data path and view models for 300 frames without a window.

use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_hertzscape-client"))
        .args(args)
        .output()
        .expect("spawn hertzscape-client")
}

#[test]
fn c01_headless_check_local_chirp_300_frames() {
    let out = run(&[
        "--source",
        "gen:chirp",
        "--frames",
        "300",
        "--headless-check",
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "exit {:?}\nstdout: {stdout}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("300 spectrum frames"), "{stdout}");
}

#[test]
fn c01_headless_check_fails_on_bad_source() {
    let out = run(&["--source", "bogus:x", "--frames", "10", "--headless-check"]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn c01_bad_arguments_exit_2() {
    assert_eq!(run(&["--frobnicate"]).status.code(), Some(2));
    assert_eq!(run(&["--help"]).status.code(), Some(0));
}
