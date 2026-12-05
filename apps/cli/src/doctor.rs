//! `hertzscape doctor`: one line per environment check (OK / WARN / FAIL) with a remedy.
//! Exit code 1 only when a check FAILs; WARN is informational.

use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};

use clap::Args;
use serde::Serialize;

use crate::CliError;
use crate::webdir::{self, WebDir};

#[derive(Args)]
pub struct DoctorArgs {
    /// Print the checks as JSON on stdout.
    #[arg(long)]
    json: bool,
    /// Port to check for `hertzscape serve`.
    #[arg(long, default_value_t = 7878)]
    port: u16,
    /// Skip the GPU adapter probe used by `analyze --png`.
    #[arg(long)]
    no_gpu: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Status::Ok => "OK",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
    /// One-line fix; empty when the check passed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remedy: String,
}

fn check(name: &'static str, status: Status, detail: impl Into<String>, remedy: &str) -> Check {
    Check {
        name,
        status,
        detail: detail.into(),
        remedy: if status == Status::Ok {
            String::new()
        } else {
            remedy.to_string()
        },
    }
}

pub fn run(a: DoctorArgs) -> Result<(), CliError> {
    let mut checks = vec![
        web_check(),
        audio_check(),
        if a.no_gpu {
            check("gpu", Status::Ok, "skipped (--no-gpu)", "")
        } else {
            gpu_check()
        },
        d2_check(),
        sdr_check(),
        port_check(a.port),
    ];
    if let Some(c) = sandbox_check() {
        checks.push(c);
    }
    let failed = checks.iter().any(|c| c.status == Status::Fail);
    let mut out = std::io::stdout().lock();
    if a.json {
        let v = serde_json::json!({ "ok": !failed, "checks": checks });
        serde_json::to_writer_pretty(&mut out, &v).map_err(CliError::rt)?;
        writeln!(out).map_err(CliError::rt)?;
    } else {
        for c in &checks {
            let mut line = format!("{:<4} {:<8} {}", c.status.label(), c.name, c.detail);
            if !c.remedy.is_empty() {
                line.push_str(" -- fix: ");
                line.push_str(&c.remedy);
            }
            writeln!(out, "{line}").map_err(CliError::rt)?;
        }
        drop(out);
        if !failed {
            eprintln!(
                "Next steps:\n  1. hertzscape serve --source 'gen:sine?f=1000' --port {}   # then open the printed URL\n  2. hertzscape sources                                     # list inputs\n  3. hertzscape --help",
                a.port
            );
        }
    }
    if failed {
        Err(CliError::Runtime(
            "doctor: one or more checks failed".into(),
        ))
    } else {
        Ok(())
    }
}

fn web_check() -> Check {
    match webdir::resolve_default(None) {
        Ok(Some(WebDir { dir, via })) => check(
            "web",
            Status::Ok,
            format!("{} (via {via})", dir.display()),
            "",
        ),
        Ok(None) => check(
            "web",
            Status::Warn,
            "web viewer assets not found; `serve` runs API-only",
            "run scripts/install.sh, or pass --web-dir / set HERTZSCAPE_WEB_DIR to a built web/dist",
        ),
        Err(e) => check(
            "web",
            Status::Fail,
            e,
            "point HERTZSCAPE_WEB_DIR at a directory containing index.html, or unset it",
        ),
    }
}

#[cfg(feature = "audio")]
fn audio_check() -> Check {
    let n = sa_ingest::list_sources()
        .iter()
        .filter(|s| s.kind == sa_core::SourceKind::Audio)
        .count();
    if n > 0 {
        check(
            "audio",
            Status::Ok,
            format!("{n} input device(s); see `hertzscape sources`"),
            "",
        )
    } else {
        check(
            "audio",
            Status::Warn,
            "audio feature compiled but no input devices found",
            audio_remedy(),
        )
    }
}

/// What to check when no audio input is found, in the host OS's own terms.
#[cfg(feature = "audio")]
fn audio_remedy() -> &'static str {
    if cfg!(target_os = "windows") {
        "connect a microphone or line input, and allow desktop apps to use it (Settings > Privacy & security > Microphone)"
    } else if cfg!(target_os = "macos") {
        "connect a microphone or line input, and allow microphone access for this app or terminal (System Settings > Privacy & Security > Microphone)"
    } else {
        "connect a microphone/line input or check PipeWire/PulseAudio/ALSA permissions"
    }
}

#[cfg(not(feature = "audio"))]
fn audio_check() -> Check {
    check(
        "audio",
        Status::Warn,
        "built without the `audio` feature (no live audio inputs)",
        "optional: reinstall without `--no-audio` (needs libasound2-dev on Linux)",
    )
}

#[cfg(feature = "sdr")]
fn sdr_check() -> Check {
    check("sdr", Status::Ok, "SoapySDR support compiled", "")
}

#[cfg(not(feature = "sdr"))]
fn sdr_check() -> Check {
    check(
        "sdr",
        Status::Warn,
        "built without the `sdr` feature (rtl_tcp: still works)",
        "optional: reinstall with `scripts/install.sh --features sdr` (needs libsoapysdr-dev)",
    )
}

#[cfg(feature = "render")]
fn gpu_check() -> Check {
    use sa_render::{HeadlessOptions, Renderer};
    let probe = |software: bool| -> Result<String, String> {
        let r = pollster::block_on(Renderer::new_headless_with(
            16,
            16,
            HeadlessOptions {
                software,
                gpu_timing: false,
            },
        ))
        .map_err(|e| e.to_string())?;
        Ok(r.adapter_info()
            .map(|i| format!("{} ({:?}, {:?})", i.name, i.backend, i.device_type))
            .unwrap_or_else(|| "unknown adapter".into()))
    };
    // Adapter setup can hang on broken drivers: probe on a thread with a deadline.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = match probe(false) {
            Ok(s) => Ok((s, false)),
            Err(e) => probe(true)
                .map(|s| (s, true))
                .map_err(|e2| format!("{e}; {e2}")),
        };
        let _ = tx.send(r);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(Ok((name, false))) => check("gpu", Status::Ok, format!("analyze --png: {name}"), ""),
        Ok(Ok((name, true))) => check(
            "gpu",
            Status::Warn,
            format!("only the software adapter works: {name}"),
            "use `analyze --png ... --software`, or install Vulkan/GL drivers (mesa-vulkan-drivers)",
        ),
        Ok(Err(e)) => check(
            "gpu",
            Status::Warn,
            format!("no wgpu adapter for analyze --png: {e}"),
            "install Vulkan/GL drivers (mesa-vulkan-drivers); JSON/CSV export still works",
        ),
        Err(_) => check(
            "gpu",
            Status::Warn,
            "GPU adapter probe timed out after 15 s",
            "check GPU drivers; try HERTZSCAPE_SOFTWARE=1 or `analyze --software`",
        ),
    }
}

#[cfg(not(feature = "render"))]
fn gpu_check() -> Check {
    check(
        "gpu",
        Status::Warn,
        "built without the `render` feature (analyze --png unavailable)",
        "optional: reinstall with default features to enable PNG export",
    )
}

fn d2_check() -> Check {
    match crate::find_on_path("d2") {
        Some(p) => check("d2", Status::Ok, p.display().to_string(), ""),
        None => check(
            "d2",
            Status::Warn,
            "`d2` not on PATH (optional, for `pipeline --svg`)",
            "install from https://d2lang.com, or use `pipeline --emit d2` text output",
        ),
    }
}

fn port_check(port: u16) -> Check {
    match TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))) {
        Ok(_) => check("port", Status::Ok, format!("127.0.0.1:{port} is free"), ""),
        Err(e) => check(
            "port",
            Status::Warn,
            format!("127.0.0.1:{port} unavailable ({e})"),
            "stop the other server or use `hertzscape serve --port <N>`",
        ),
    }
}

/// Linux only: Electron's Chromium sandbox under AppArmor's unprivileged-userns restriction.
fn sandbox_check() -> Option<Check> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let v = std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
        .ok()
        .map(|s| s.trim().to_string());
    Some(match v.as_deref() {
        Some("1") => check(
            "sandbox",
            Status::Warn,
            "kernel.apparmor_restrict_unprivileged_userns=1: desktop .deb is fine (setuid chrome-sandbox); AppImage and dev `npm start` are not",
            "dev: `cd electron && npm run setup-sandbox`; AppImage cannot be setuid, so install the .deb instead",
        ),
        Some(s) => check(
            "sandbox",
            Status::Ok,
            format!("unprivileged user namespaces allowed (restrict={s})"),
            "",
        ),
        None => check("sandbox", Status::Ok, "no AppArmor userns restriction", ""),
    })
}

#[cfg(all(test, feature = "audio"))]
mod tests {
    use super::audio_remedy;

    #[test]
    fn n07_audio_remedy_names_this_os_audio_settings() {
        let r = audio_remedy();
        if cfg!(target_os = "linux") {
            assert!(r.contains("PipeWire"), "{r}");
        } else {
            assert!(!r.contains("ALSA") && !r.contains("PipeWire"), "{r}");
            assert!(r.contains("Privacy"), "{r}");
        }
    }
}
