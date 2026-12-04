//! Where `serve` finds the web viewer. Order: `--web-dir`, `$HERTZSCAPE_WEB_DIR`, `./web/dist`,
//! `<exe_dir>/../share/hertzscape/web` (installed layout), `$XDG_DATA_HOME/hertzscape/web`
//! (default `~/.local/share`). Explicit choices must be directories; fallbacks must contain
//! `index.html`.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

pub const ENV: &str = "HERTZSCAPE_WEB_DIR";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    Flag,
    Env,
    Cwd,
    Exe,
    XdgData,
}

impl fmt::Display for Via {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Via::Flag => "--web-dir",
            Via::Env => "$HERTZSCAPE_WEB_DIR",
            Via::Cwd => "./web/dist",
            Via::Exe => "install prefix",
            Via::XdgData => "XDG data dir",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebDir {
    pub dir: PathBuf,
    pub via: Via,
}

/// Inputs to the lookup, injectable for tests.
pub struct Lookup<'a> {
    pub flag: Option<PathBuf>,
    pub env: Option<OsString>,
    pub cwd: &'a Path,
    pub exe: Option<PathBuf>,
    pub xdg_data: Option<PathBuf>,
}

pub fn resolve(l: Lookup<'_>) -> Result<Option<WebDir>, String> {
    let explicit = l.flag.map(|d| (d, Via::Flag)).or_else(|| {
        l.env
            .filter(|v| !v.is_empty())
            .map(|v| (v.into(), Via::Env))
    });
    if let Some((dir, via)) = explicit {
        return if dir.is_dir() {
            Ok(Some(WebDir { dir, via }))
        } else {
            Err(format!("{via} {} is not a directory", dir.display()))
        };
    }
    let mut cands = vec![(l.cwd.join("web/dist"), Via::Cwd)];
    if let Some(bin) = l.exe.as_deref().and_then(Path::parent) {
        cands.push((bin.join("../share/hertzscape/web"), Via::Exe));
    }
    if let Some(d) = l.xdg_data {
        cands.push((d.join("hertzscape/web"), Via::XdgData));
    }
    Ok(cands
        .into_iter()
        .find(|(d, _)| d.join("index.html").is_file())
        .map(|(d, via)| WebDir {
            dir: d.canonicalize().unwrap_or(d),
            via,
        }))
}

/// Lookup against the real process environment.
pub fn resolve_default(flag: Option<PathBuf>) -> Result<Option<WebDir>, String> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let xdg_data = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    resolve(Lookup {
        flag,
        env: std::env::var_os(ENV),
        cwd: &cwd,
        exe: std::env::current_exe().ok(),
        xdg_data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hz-webdir-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn viewer(d: &Path) -> PathBuf {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("index.html"), "<html></html>").unwrap();
        d.canonicalize().unwrap()
    }

    fn lookup<'a>(cwd: &'a Path, root: &Path) -> Lookup<'a> {
        Lookup {
            flag: None,
            env: None,
            cwd,
            exe: Some(root.join("prefix/bin/hertzscape")),
            xdg_data: Some(root.join("xdg")),
        }
    }

    #[test]
    fn n01_web_dir_resolution_order() {
        let root = tmpdir("order");
        let cwd = root.join("cwd");
        std::fs::create_dir_all(&cwd).unwrap();
        // Nothing present: None.
        assert_eq!(resolve(lookup(&cwd, &root)).unwrap(), None);
        // XDG data dir is the last fallback.
        let xdg = viewer(&root.join("xdg/hertzscape/web"));
        let r = resolve(lookup(&cwd, &root)).unwrap().unwrap();
        assert_eq!((r.dir, r.via), (xdg, Via::XdgData));
        // Installed prefix beats XDG.
        std::fs::create_dir_all(root.join("prefix/bin")).unwrap();
        let pre = viewer(&root.join("prefix/share/hertzscape/web"));
        let r = resolve(lookup(&cwd, &root)).unwrap().unwrap();
        assert_eq!((r.dir, r.via), (pre, Via::Exe));
        // ./web/dist beats the prefix.
        let cw = viewer(&cwd.join("web/dist"));
        let r = resolve(lookup(&cwd, &root)).unwrap().unwrap();
        assert_eq!((r.dir, r.via), (cw, Via::Cwd));
        // Env beats cwd; flag beats env.
        let e = viewer(&root.join("env"));
        let f = viewer(&root.join("flag"));
        let mut l = lookup(&cwd, &root);
        l.env = Some(e.clone().into());
        assert_eq!(resolve(l).unwrap().unwrap().via, Via::Env);
        let mut l = lookup(&cwd, &root);
        l.env = Some(e.into());
        l.flag = Some(f.clone());
        assert_eq!(
            resolve(l).unwrap().unwrap(),
            WebDir {
                dir: f,
                via: Via::Flag
            }
        );
    }

    #[test]
    fn n01_fallback_without_index_html_is_skipped() {
        let root = tmpdir("noindex");
        std::fs::create_dir_all(root.join("web/dist")).unwrap();
        let l = Lookup {
            flag: None,
            env: Some(OsString::new()),
            cwd: &root,
            exe: None,
            xdg_data: None,
        };
        assert_eq!(resolve(l).unwrap(), None);
    }

    #[test]
    fn n01_explicit_missing_dir_is_an_error() {
        let root = tmpdir("missing");
        let mut l = lookup(&root, &root);
        l.env = Some(root.join("nope").into());
        let e = resolve(l).unwrap_err();
        assert!(
            e.contains("HERTZSCAPE_WEB_DIR") && e.contains("nope"),
            "{e}"
        );
        let mut l = lookup(&root, &root);
        l.flag = Some(root.join("nope2"));
        assert!(resolve(l).unwrap_err().contains("--web-dir"));
    }
}
