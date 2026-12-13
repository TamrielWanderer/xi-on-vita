//! The graphics back end host64 draws with: Settings › Game graphics › Graphics API.
//!
//! host64 picks one at start from `--gfx <id>`, and uses its own default when that is missing or
//! names one it cannot start. Which back ends a client has comes from `host64 --features`, whose
//! JSON lists them in its `gfx` array, the default first:
//!
//! ```json
//! "gfx": [{"id": "d3d12", "title": "Direct3D 12"}, {"id": "gl", "title": "OpenGL"}]
//! ```
//!
//! A client without that list has only its platform's default. The settings show every back end
//! this platform has, and mark the ones the client lacks.
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Every back end host64 has on this platform: (id, title), the platform's default first.
pub fn platform() -> &'static [(&'static str, &'static str)] {
    if cfg!(target_os = "windows") {
        &[("d3d12", "Direct3D 12"), ("d3d11", "Direct3D 11"), ("vulkan", "Vulkan"), ("gl", "OpenGL")]
    } else if cfg!(target_os = "macos") {
        &[("metal", "Metal")]
    } else if cfg!(target_os = "linux") {
        &[("vulkan", "Vulkan"), ("gl", "OpenGL")]
    } else {
        &[]
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Backend {
    pub id: String,
    pub title: String,
    /// In the client the launcher runs
    #[serde(default)]
    pub available: bool,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Backends {
    pub backends: Vec<Backend>,
    /// The client's own pick, used when the setting is Automatic
    pub default: String,
    /// Whether the client listed its back ends (--features); else the platform's default is
    /// assumed to be its only one
    pub reported: bool,
}

#[derive(Deserialize)]
struct Features {
    #[serde(default)]
    gfx: Option<Vec<Backend>>,
}

/// What host64 --features lists, if it lists any back ends.
fn parse(json: &str) -> Option<Vec<Backend>> {
    let f: Features = serde_json::from_str(json.trim()).ok()?;
    f.gfx.filter(|g| !g.is_empty())
}

/// The platform's back ends, marked by what the client has; any the client has beyond them after.
fn merge(reported: Option<Vec<Backend>>) -> Backends {
    let plat = platform();
    let has: Vec<String> = match &reported {
        Some(r) => r.iter().map(|b| b.id.clone()).collect(),
        None => plat.first().map(|(id, _)| id.to_string()).into_iter().collect(),
    };
    let mut backends: Vec<Backend> = plat
        .iter()
        .map(|(id, title)| Backend { id: id.to_string(), title: title.to_string(), available: has.iter().any(|h| h == id) })
        .collect();
    for b in reported.iter().flatten() {
        if !plat.iter().any(|(id, _)| *id == b.id) {
            backends.push(Backend { available: true, ..b.clone() });
        }
    }
    Backends { default: has.first().cloned().unwrap_or_default(), backends, reported: reported.is_some() }
}

/// `host --features`, given a few seconds. A client too old to know the option would try to start
/// the game instead; it is stopped and taken as listing nothing.
fn features(host: &Path) -> Option<String> {
    let mut cmd = Command::new(host);
    cmd.arg("--features").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(dir) = host.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    Some(out)
}

/// The back ends for Settings, from the client at `host`.
pub fn backends(host: &Path) -> Backends {
    let reported = host.exists().then(|| features(host)).flatten().as_deref().and_then(parse);
    merge(reported)
}

/// host64's arguments for the setting: none for Automatic.
pub fn args(gfx: &str) -> Vec<String> {
    match gfx.trim() {
        "" => Vec::new(),
        id => vec!["--gfx".into(), id.into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_features_list() {
        let json = r#"{"format": "xi-features/1", "build": "x", "version": "0.2.60", "features": [],
            "gfx": [{"id": "vulkan", "title": "Vulkan"}, {"id": "gl", "title": "OpenGL"}]}"#;
        let g = parse(json).unwrap();
        assert_eq!(g.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), ["vulkan", "gl"]);
        assert!(parse(r#"{"format": "xi-features/1", "features": []}"#).is_none());
        assert!(parse(r#"{"gfx": []}"#).is_none());
        assert!(parse("usage: host64 --game <folder>").is_none());
    }

    #[test]
    fn an_old_client_has_the_platforms_default() {
        let b = merge(None);
        assert!(!b.reported);
        if let Some((id, _)) = platform().first() {
            assert_eq!(b.default, *id);
            assert_eq!(b.backends.iter().filter(|b| b.available).count(), 1);
            assert_eq!(b.backends.len(), platform().len());
        }
    }

    #[test]
    fn the_clients_list_marks_the_platforms() {
        let reported = vec![
            Backend { id: "gl".into(), title: "OpenGL".into(), available: false },
            Backend { id: "webgpu".into(), title: "WebGPU".into(), available: false },
        ];
        let b = merge(Some(reported));
        assert!(b.reported);
        assert_eq!(b.default, "gl");
        let n = platform().len();
        let extra: Vec<&str> = b.backends[n..].iter().map(|x| x.id.as_str()).collect();
        let gl_known = platform().iter().any(|(id, _)| *id == "gl");
        assert_eq!(extra, if gl_known { vec!["webgpu"] } else { vec!["gl", "webgpu"] });
        assert!(b.backends[n..].iter().all(|x| x.available));
        for x in &b.backends[..n] {
            assert_eq!(x.available, x.id == "gl");
        }
    }

    #[test]
    fn automatic_passes_nothing() {
        assert!(args("").is_empty());
        assert_eq!(args("d3d11"), ["--gfx", "d3d11"]);
    }
}
