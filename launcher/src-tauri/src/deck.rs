//! The launcher with a controller, and on a Steam Deck in Game Mode: where it runs (deck(): full
//! screen, the window's controller hints), the controller itself (read here with gilrs and sent to
//! the window as `pad` events, since WebKitGTK's Gamepad API is often built without), Steam's
//! on-screen keyboard for a text field, and finding the game's files without a file dialog (a search
//! of the usual places, and a folder browser the window draws).

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

#[derive(Serialize, Clone)]
pub struct Platform {
    /// "macos", "windows" or "linux"
    pub os: &'static str,
    /// a Steam Deck (or SteamOS) in Game Mode: full screen, controller first
    pub deck: bool,
    /// started by Steam (its overlay and on-screen keyboard are there)
    pub steam: bool,
}

fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty() && v != "0")
}

pub fn platform() -> Platform {
    let os = if cfg!(target_os = "macos") { "macos" } else if cfg!(windows) { "windows" } else { "linux" };
    // Steam sets SteamDeck=1 on a Deck, and Game Mode runs everything under gamescope
    let gamescope = env_set("GAMESCOPE_WAYLAND_DISPLAY") || env_set("SteamGamepadUI");
    let deck = os == "linux" && (env_set("SteamDeck") || gamescope || env_set("XI_DECK"));
    let steam = env_set("SteamAppId") || env_set("SteamGameId") || env_set("SteamEnv") || gamescope;
    Platform { os, deck, steam }
}

/// Steam's on-screen keyboard (Game Mode does not open it for a text field by itself). Nothing when
/// Steam is not there.
pub fn show_keyboard() {
    if !platform().steam {
        return;
    }
    let url = "steam://open/keyboard?XPosition=0&YPosition=0&Mode=0";
    let ok = crate::installer::system("steam").arg(url).spawn().is_ok();
    if !ok {
        let _ = crate::installer::system("xdg-open").arg(url).spawn();
    }
}

/* --- the controller ------------------------------------------------------------------------------------------- */

/// What the window gets: one name per press, and the directions again while held.
#[derive(Serialize, Clone)]
pub struct Pad {
    pub button: &'static str,
}

/// A direction being held: by the d-pad or the stick, since when, and when it was last sent.
#[derive(Clone, Copy)]
struct Held {
    dir: &'static str,
    stick: bool,
    since: Instant,
    last: Instant,
}

/// Reads every controller (the Deck's own is Steam's virtual one) and sends `pad` events; a held
/// direction repeats after 400 ms every 120 ms. The stick counts as the d-pad past half way.
pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let Ok(mut gilrs) = gilrs::Gilrs::new() else {
            return;
        };
        let mut held: Option<Held> = None;
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        let send = |b: &'static str| {
            let _ = app.emit("pad", Pad { button: b });
        };
        loop {
            let now = Instant::now();
            while let Some(ev) = gilrs.next_event() {
                use gilrs::{Axis, Button, EventType};
                let name = |b: Button| -> Option<&'static str> {
                    Some(match b {
                        Button::DPadUp => "up",
                        Button::DPadDown => "down",
                        Button::DPadLeft => "left",
                        Button::DPadRight => "right",
                        Button::South => "a",
                        Button::East => "b",
                        Button::West => "x",
                        Button::North => "y",
                        Button::LeftTrigger => "lb",
                        Button::RightTrigger => "rb",
                        Button::Start => "start",
                        Button::Select => "back",
                        _ => return None,
                    })
                };
                match ev.event {
                    EventType::ButtonPressed(b, _) => {
                        if let Some(n) = name(b) {
                            send(n);
                            if matches!(n, "up" | "down" | "left" | "right") {
                                held = Some(Held { dir: n, stick: false, since: now, last: now });
                            }
                        }
                    }
                    EventType::ButtonReleased(b, _) => {
                        if held.is_some_and(|h| !h.stick && Some(h.dir) == name(b)) {
                            held = None;
                        }
                    }
                    EventType::AxisChanged(Axis::LeftStickX, v, _) => sx = v,
                    EventType::AxisChanged(Axis::LeftStickY, v, _) => sy = v,
                    _ => {}
                }
            }
            // the stick as a d-pad, unless the d-pad itself is held
            if !held.is_some_and(|h| !h.stick) {
                let stick = if sx.abs() > 0.5 || sy.abs() > 0.5 {
                    Some(if sx.abs() > sy.abs() { if sx > 0.0 { "right" } else { "left" } } else if sy > 0.0 { "up" } else { "down" })
                } else {
                    None
                };
                match stick {
                    Some(d) if held.map_or(true, |h| h.dir != d) => {
                        send(d);
                        held = Some(Held { dir: d, stick: true, since: now, last: now });
                    }
                    None => held = None,
                    _ => {}
                }
            }
            if let Some(h) = held.as_mut() {
                if now.duration_since(h.since) > Duration::from_millis(400) && now.duration_since(h.last) > Duration::from_millis(120) {
                    send(h.dir);
                    h.last = now;
                }
            }
            std::thread::sleep(Duration::from_millis(16));
        }
    });
}

/* --- finding the game's files ----------------------------------------------------------------------------------- */

/// A folder with FFXiMain.dll in it: a FINAL FANTASY XI install.
fn is_game(dir: &Path) -> bool {
    dir.join("FFXiMain.dll").is_file()
}

/// Where FINAL FANTASY XI installs may be, searched a few levels deep: the home folder, removable
/// drives (a Deck's SD card), and every Wine or Proton prefix's Program Files (PlayOnline's own
/// layout: PlayOnline/SquareEnix/FINAL FANTASY XI).
pub fn find_games() -> Vec<String> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut roots: Vec<PathBuf> = vec![home.clone()];
    for media in ["/run/media", "/media", "/mnt"] {
        if let Ok(entries) = std::fs::read_dir(media) {
            for e in entries.flatten() {
                roots.push(e.path());
                // /run/media/<user>/<card>
                if let Ok(inner) = std::fs::read_dir(e.path()) {
                    roots.extend(inner.flatten().map(|i| i.path()).filter(|p| p.is_dir()));
                }
            }
        }
    }
    let mut found: Vec<PathBuf> = Vec::new();
    // Steam's Proton prefixes, wherever a library is
    for lib in [home.join(".local/share/Steam/steamapps"), home.join(".steam/steam/steamapps")]
        .into_iter()
        .chain(roots.iter().map(|r| r.join("steamapps")))
        .chain(roots.iter().map(|r| r.join("SteamLibrary/steamapps")))
    {
        if let Ok(apps) = std::fs::read_dir(lib.join("compatdata")) {
            for app in apps.flatten() {
                for pf in ["Program Files (x86)", "Program Files"] {
                    let d = app.path().join("pfx/drive_c").join(pf).join("PlayOnline/SquareEnix/FINAL FANTASY XI");
                    if is_game(&d) {
                        found.push(d);
                    }
                }
            }
        }
    }
    // the rest: a breadth-first look a few levels down, skipping what cannot hold an install
    let skip = ["node_modules", ".cache", "proc", "sys", ".git", "compatdata", "shadercache"];
    let mut queue: std::collections::VecDeque<(PathBuf, u32)> = roots.into_iter().map(|r| (r, 0)).collect();
    let mut seen = 0u32;
    while let Some((dir, depth)) = queue.pop_front() {
        seen += 1;
        if seen > 40_000 {
            break;
        }
        if is_game(&dir) {
            found.push(dir);
            continue;
        }
        if depth >= 7 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let hidden_ok = name == ".wine" || name == ".local" || name == ".steam";
            if (name.starts_with('.') && !hidden_ok) || skip.contains(&name.as_str()) {
                continue;
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                queue.push_back((e.path(), depth + 1));
            }
        }
    }
    let mut out: Vec<String> = Vec::new();
    for p in found {
        let s = crate::game::plain_path(&p.canonicalize().unwrap_or(p).to_string_lossy());
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// FINAL FANTASY XI installs in the fixed places they usually are, without a search: the launcher's
/// own install folder (gamefiles), Program Files on Windows, and the Program Files of CrossOver
/// bottles and Wine prefixes (deeper than find_games looks). Quick, for the setup's list of games.
pub fn known_games() -> Vec<String> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    let tail = Path::new("PlayOnline").join("SquareEnix").join("FINAL FANTASY XI");
    let mut dirs: Vec<PathBuf> = vec![crate::gamefiles::game_dir(&crate::gamefiles::default_root())];
    for var in ["ProgramFiles(x86)", "ProgramFiles", "ProgramW6432"] {
        if let Some(pf) = std::env::var_os(var) {
            dirs.push(PathBuf::from(pf).join(&tail));
        }
    }
    // Wine-style prefixes: ~/.wine, CrossOver's bottles, Lutris' and Heroic's games
    let mut prefixes: Vec<PathBuf> = vec![home.join(".wine")];
    for parent in [home.join("Library/Application Support/CrossOver/Bottles"), home.join("Games"), home.join("Games/Heroic/Prefixes/default")] {
        if let Ok(entries) = std::fs::read_dir(&parent) {
            prefixes.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
    }
    for pre in prefixes {
        for pf in ["Program Files (x86)", "Program Files"] {
            dirs.push(pre.join("drive_c").join(pf).join(&tail));
        }
    }
    let mut out: Vec<String> = Vec::new();
    for d in dirs.into_iter().filter(|d| is_game(d)) {
        let s = crate::game::plain_path(&d.canonicalize().unwrap_or(d).to_string_lossy());
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

#[derive(Serialize)]
pub struct Listing {
    pub path: String,
    pub parent: Option<String>,
    /// the folders in it, by name
    pub dirs: Vec<String>,
    /// it is an install itself
    pub game: bool,
}

/// One folder for the window's folder browser (the home folder when path is empty).
pub fn list_dirs(path: &str) -> Result<Listing, String> {
    let dir = if path.is_empty() { std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")) } else { PathBuf::from(path) };
    let mut dirs: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    dirs.sort_by_key(|d| d.to_lowercase());
    Ok(Listing {
        path: dir.to_string_lossy().into_owned(),
        parent: dir.parent().map(|p| p.to_string_lossy().into_owned()),
        dirs,
        game: is_game(&dir),
    })
}
