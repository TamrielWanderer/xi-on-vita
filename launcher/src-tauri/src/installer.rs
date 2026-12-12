//! Installing and rebuilding the recompiled client (host64), as xi-on-anything's tools/install-source.sh does.
//!
//! The client is translated and compiled on this machine from the player's own game files, so it
//! is made for one game build: after an update that changes FFXiMain.dll it has to be rebuilt.
//! status() says whether what is built matches an install; install() builds it.
//!
//! The client has a version of its own too (runtime.json in xi-on-anything, raised when main changes
//! what a built client does). Each build stamps it beside the client (runtime.json in the app's
//! Resources, or beside host64); a stamp older than main's manifest, or none, means rebuild. Linux
//! builds the kit's commit, not main's, so it compares with the kit's manifest (kit.json, published
//! beside the kit): main may raise its version before a new kit is out, and a client rebuilt from the
//! old kit would never reach it.
//!
//!   macOS    install-source.sh: Apple silicon, Xcode's command line tools (asked for when missing), the
//!            sources in ~/Library/Application Support/xi-on-anything/source (cloned, or updated to
//!            the newest), then tools/setup.py with the account's answers as options: it builds
//!            "Final Fantasy XI.app" and copies it to /Applications (~/Applications if it cannot).
//!   Windows  nothing installed beforehand: the launcher downloads its toolchain (TOOLCHAIN, made by
//!            tools/make_win_toolchain.py: llvm-mingw, an embeddable Python, SDL3) to
//!            %LOCALAPPDATA%\xi-on-anything\toolchain, and the sources as a tarball (no git) to
//!            %LOCALAPPDATA%\xi-on-anything\source; then tools/prepare.py and tools/build_mingw.py host64
//!            with them: build\host64.exe there.
//!   Linux    (x86_64 or aarch64: the Steam Deck, any distribution with glibc 2.35+) no compiler,
//!            headers or git needed: the launcher fetches zig (the compiler), capstone and pefile (for the system's
//!            python3), the kit (xi-on-anything's tools/linux/kit.sh: everything that is not the game,
//!            prebuilt) and the sources of the kit's commit, all into $XDG_DATA_HOME/xi-on-anything;
//!            then tools/build_posix.py prepare and host64 --kit: source/build/host64.
//!
//! Each client is made for one game build, so accounts on servers with different game builds (retail
//! and CatsEyeXI, say) each need their own (macOS): the app in /Applications is used for the build it
//! was made for, and other builds get theirs in <owned dir's parent>/clients/<build>.
//!
//! In a development (debug) build, an xi-on-anything checkout beside this repository (../ffxi-pc/xi-on-anything) is used when the launcher has no
//! sources of its own, and is never fetched into or switched: its working tree is the developer's.

use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const REPO: &str = "https://github.com/ff-on-anything/xi-on-anything.git";
pub const BRANCH: &str = "main";
/// main's newest commit, as its bare SHA (the API's "sha" media type): the runtime.json at that commit
/// is never stale, where the branch's raw file is served from a cache for up to 5 minutes after a push
const MAIN_SHA_URL: &str = "https://api.github.com/repos/ff-on-anything/xi-on-anything/commits/main";
/// runtime.json at a commit ({} is the SHA), or at the branch when the API cannot be reached (its
/// unauthenticated limit is 60 calls an hour)
const MANIFEST_AT: &str = "https://raw.githubusercontent.com/ff-on-anything/xi-on-anything/{}/runtime.json";
/// how long a fetched manifest is trusted before asking GitHub again (Play always asks: Fetch::Fresh)
const MANIFEST_TTL: Duration = Duration::from_secs(60);
const APP_NAME: &str = "Final Fantasy XI";
/// Windows: the sources as a tarball of BRANCH
const TARBALL_URL: &str = "https://codeload.github.com/ff-on-anything/xi-on-anything/tar.gz/refs/heads/main";
/// Windows: what a launcher-owned source folder holds instead of .git
const SOURCE_MARK: &str = ".xi-source";

/// The Windows toolchain archive (tools/make_win_toolchain.py), a pre-release of the public repository
/// so installed launchers never take it for an update of themselves.
struct Toolchain {
    id: &'static str,
    url: &'static str,
    sha256: &'static str,
}

const TOOLCHAIN: Toolchain = Toolchain {
    id: "2b53c93af598",
    url: "https://github.com/ff-on-anything/xi-on-anything/releases/download/win-toolchain-2b53c93af598/xi-win-toolchain-2b53c93af598.tar.gz",
    sha256: "3941069a7cf85d4f7ee3472d09c6e0220a52ad9ecfe87eb6c6813f83375f292b",
};

/// Where the client's sources are, and whether the launcher may update them.
pub struct Source {
    pub dir: PathBuf,
    /// the launcher cloned it: fetching and resetting it is fine
    pub owned: bool,
}

/// The launcher's data folder, shared with the game and its tools: the sources, toolchains, clients
/// and Android tools go in it.
pub(crate) const DATA_DIR: &str = "xi-on-anything";
/// The data folder's old name, renamed to DATA_DIR once (migrate_data_root).
const OLD_DATA_DIR: &str = "FFXIRecompile";

/// Where the data folder goes: ~/Library/Application Support (macOS), $XDG_DATA_HOME or
/// ~/.local/share (Linux), %LOCALAPPDATA% (Windows).
fn data_base() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else if cfg!(target_os = "linux") {
        std::env::var_os("XDG_DATA_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    } else {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }
}

/// The data folder: ~/Library/Application Support/xi-on-anything (macOS),
/// $XDG_DATA_HOME/xi-on-anything (Linux), %LOCALAPPDATA%\xi-on-anything (Windows).
pub(crate) fn data_root() -> Option<PathBuf> {
    data_base().map(|b| b.join(DATA_DIR))
}

/// Linux: the data folder, where the sources, the kit and the tools go
pub(crate) fn linux_root() -> Option<PathBuf> {
    data_root()
}

/// Renames the old data folder (FFXIRecompile) to the new one once, when only the old one is there.
/// The game does the same with its own FFXI folder in it, so whichever runs first moves it. When both
/// are there, both are left and the new one is used.
pub fn migrate_data_root() {
    if let Some(base) = data_base() {
        if let Some(said) = migrate_in(&base) {
            eprintln!("{said}");
        }
    }
}

/// migrate_data_root in `base`: what it did, or None when there was nothing to do.
fn migrate_in(base: &Path) -> Option<String> {
    let (old, new) = (base.join(OLD_DATA_DIR), base.join(DATA_DIR));
    if !old.is_dir() {
        return None;
    }
    if new.exists() {
        return Some(format!("data folder: {} and {} are both there; using {}", old.display(), new.display(), new.display()));
    }
    Some(match std::fs::rename(&old, &new) {
        Ok(()) => format!("data folder: renamed {} to {}", old.display(), new.display()),
        Err(e) => format!("data folder: could not rename {} to {}: {e}", old.display(), new.display()),
    })
}

pub(crate) fn owned_dir() -> Option<PathBuf> {
    data_root().map(|r| r.join("source"))
}

pub fn source() -> Source {
    let owned = owned_dir().unwrap_or_else(|| PathBuf::from("xi-on-anything-source"));
    // a clone, a tarball of the kit's commit (Linux), or a tarball of main (Windows)
    if owned.join(".git").is_dir() || owned.join(COMMIT_STAMP).is_file() || owned.join(SOURCE_MARK).is_file() {
        return Source { dir: owned, owned: true };
    }
    // development runs only: a release build on a developer's machine installs as a player's does,
    // rather than building in (and over) their checkout
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ffxi-pc/xi-on-anything");
    if cfg!(debug_assertions) && dev.join("tools").join("setup.py").is_file() {
        return Source { dir: dev, owned: false };
    }
    Source { dir: owned, owned: true }
}

/// The program of the app setup.py puts in `dir`.
fn app_program(dir: &Path) -> PathBuf {
    dir.join(format!("{APP_NAME}.app/Contents/MacOS/{APP_NAME}"))
}

/// Where setup.py puts the app by default (macOS): /Applications, else ~/Applications.
fn shared_app() -> Option<PathBuf> {
    let mut dirs = vec![PathBuf::from("/Applications")];
    if let Some(h) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(h).join("Applications"));
    }
    dirs.into_iter().map(|d| app_program(&d)).find(|p| p.exists())
}

/// macOS: the folder for a client made for `build` when the shared app is made for another.
fn build_dir(build: &str) -> Option<PathBuf> {
    owned_dir()?.parent().map(|p| p.join("clients").join(build))
}

/// The installed app's program (macOS), else the sources' build: the host64 the launcher runs when
/// it does not know the game build.
pub fn host_path() -> PathBuf {
    let src = source();
    if cfg!(target_os = "macos") {
        shared_app().unwrap_or_else(|| src.dir.join("build").join("host64"))
    } else if cfg!(target_os = "linux") {
        src.dir.join("build").join("host64")
    } else {
        src.dir.join("build").join("host64.exe")
    }
}

/// The client for an install: on macOS, the one made for its game build (the shared app, or one in
/// build_dir), else where the next install puts it: the shared app's place while there is none,
/// otherwise build_dir. Elsewhere, and for a build host64 does not know, host_path().
fn host_for(build: Option<&str>) -> (PathBuf, Option<PathBuf>) {
    let (Some(build), true) = (build, cfg!(target_os = "macos")) else {
        return (host_path(), None);
    };
    let own = build_dir(build);
    if let Some(dir) = own.as_ref().filter(|d| app_program(d).exists()) {
        return (app_program(dir), Some(dir.clone()));
    }
    match shared_app() {
        // an app from before stamps was made for what the sources were last prepared for
        Some(shared) if stamped_build(&shared).or_else(|| built_for(&source().dir)).as_deref() != Some(build) => match own {
            Some(dir) => (app_program(&dir), Some(dir)),
            None => (shared, None),
        },
        _ => (host_path(), None),
    }
}

fn stamped_build(host: &Path) -> Option<String> {
    stamp(host)?.get("build")?.as_str().map(str::to_string)
}

/// The game build the sources were last prepared for (generated/build.json, a date label).
fn built_for(src: &Path) -> Option<String> {
    let text = std::fs::read_to_string(src.join("generated").join("build.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("build")?.as_str().map(str::to_string)
}

/// The stamp a build leaves beside the client (xi-on-anything's tools/buildinfo.py stamp()): the
/// app's Contents/Resources/runtime.json, else runtime.json beside host64.
fn stamp(host: &Path) -> Option<serde_json::Value> {
    let dir = host.parent()?;
    let in_app = dir.file_name().is_some_and(|n| n == "MacOS").then(|| dir.parent().map(|c| c.join("Resources")));
    let path = in_app.flatten().unwrap_or_else(|| dir.to_path_buf()).join("runtime.json");
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The version stamped on the client at `host`, if it has one.
pub fn host_version(host: &Path) -> Option<String> {
    stamp(host).and_then(|s| s.get("version")?.as_str().map(str::to_string))
}

/// runtime.json's version and min_launcher.
#[derive(Clone)]
struct Manifest {
    version: String,
    min_launcher: Option<String>,
}

fn parse_manifest(text: &str) -> Option<Manifest> {
    manifest_of(&serde_json::from_str(text).ok()?)
}

/// The kit's kit.json: the runtime.json of the commit it was made from, under "runtime".
fn parse_kit_manifest(text: &str) -> Option<Manifest> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    manifest_of(v.get("runtime")?)
}

fn manifest_of(v: &serde_json::Value) -> Option<Manifest> {
    Some(Manifest {
        version: v.get("version")?.as_str()?.to_string(),
        min_launcher: v.get("min_launcher").and_then(|m| m.as_str()).map(str::to_string),
    })
}

/// Whether a manifest fetched a moment ago will do (the window's checks) or main's must be asked
/// for now (before Play, which rebuilds the client when it is older).
#[derive(Clone, Copy, PartialEq)]
pub enum Fetch {
    Cached,
    Fresh,
}

fn get_text(agent: &ureq::Agent, url: &str, accept: &str) -> Option<String> {
    let mut r = agent.get(url).header("Accept", accept).call().ok()?;
    r.body_mut().with_config().limit(64 << 10).read_to_string().ok()
}

/// main's newest commit, when the API answers with one
fn main_sha(agent: &ureq::Agent) -> Option<String> {
    let sha = get_text(agent, MAIN_SHA_URL, "application/vnd.github.sha")?;
    let sha = sha.trim();
    (sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then(|| sha.to_string())
}

fn fetch_manifest(fetch: Fetch) -> Option<Manifest> {
    static CACHE: Mutex<Option<(Instant, Manifest)>> = Mutex::new(None);
    if fetch == Fetch::Cached {
        if let Some((at, m)) = CACHE.lock().unwrap().as_ref() {
            if at.elapsed() < MANIFEST_TTL {
                return Some(m.clone());
            }
        }
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(5))).build().into();
    let m = if cfg!(target_os = "linux") { kit_manifest(&agent)? } else { main_manifest(&agent)? };
    *CACHE.lock().unwrap() = Some((Instant::now(), m.clone()));
    Some(m)
}

/// main's runtime.json, at its newest commit
fn main_manifest(agent: &ureq::Agent) -> Option<Manifest> {
    let at = main_sha(agent).unwrap_or_else(|| BRANCH.to_string());
    parse_manifest(&get_text(agent, &MANIFEST_AT.replace("{}", &at), "*/*")?)
}

/// Linux: the published kit's version (its kit.json), which is what a build from it gets
fn kit_manifest(agent: &ureq::Agent) -> Option<Manifest> {
    parse_kit_manifest(&get_text(agent, linux_arch()?.kit_json, "*/*")?)
}

/// The client version the launcher should have built: main's (Linux: the published kit's), or the
/// sources' own when GitHub cannot be reached; a development checkout's always, since it is never
/// fetched.
fn wanted(src: &Source, fetch: Fetch) -> Option<Manifest> {
    let local = || parse_manifest(&std::fs::read_to_string(src.dir.join("runtime.json")).ok()?);
    if src.owned { fetch_manifest(fetch).or_else(local) } else { local() }
}

#[derive(Serialize, Clone)]
pub struct Status {
    /// where the sources are, and whether there are any
    pub source: String,
    pub has_source: bool,
    /// the host64 the launcher would run, and whether it is there
    pub host: String,
    pub has_host: bool,
    /// the game build it was made for, and the install's (both date labels, as meta/builds.json)
    pub built_for: Option<String>,
    pub install_build: Option<String>,
    /// the client version that is built (its stamp; None for a build from before stamps), and the
    /// one main has now (None when neither GitHub nor the sources say)
    pub runtime: Option<String>,
    pub runtime_latest: Option<String>,
    /// main's client needs a newer launcher than this one to build it
    pub launcher_too_old: bool,
    /// built, for this install's build, and not older than main
    pub ready: bool,
}

pub fn status(game: &Path) -> Status {
    status_with(game, Fetch::Cached)
}

/// status(), asking GitHub for main's version now (Fetch::Fresh) rather than taking a recent answer
pub fn status_with(game: &Path, fetch: Fetch) -> Status {
    let src = source();
    let install_build = crate::gamever::host64_build(game).ok().flatten();
    let host = host_for(install_build.as_deref()).0;
    let stamp = stamp(&host);
    let stamped = |key: &str| stamp.as_ref().and_then(|s| s.get(key)?.as_str()).map(str::to_string);
    // the stamp says what the client itself was built for; the sources may have moved on since
    let built = stamped("build").or_else(|| built_for(&src.dir));
    let runtime = stamped("version");
    let latest = wanted(&src, fetch);
    let has_host = host.exists();
    let current = latest.as_ref().map_or(true, |m| runtime.as_deref() == Some(m.version.as_str()));
    let launcher_too_old = latest.as_ref().and_then(|m| m.min_launcher.as_deref()).is_some_and(|min| {
        let ours = crate::selfupdate::numbers(env!("CARGO_PKG_VERSION"));
        crate::selfupdate::numbers(min).is_some_and(|min| ours.is_some_and(|ours| ours < min))
    });
    Status {
        source: src.dir.to_string_lossy().into_owned(),
        has_source: src.dir.join("tools").is_dir(),
        host: host.to_string_lossy().into_owned(),
        has_host,
        ready: has_host && install_build.is_some() && built == install_build && current,
        built_for: built,
        install_build,
        runtime,
        runtime_latest: latest.map(|m| m.version),
        launcher_too_old,
    }
}

/// Where an install is, for the window: step n of steps, and how far that step is (None when it
/// cannot say).
#[derive(Serialize, Clone, Default)]
pub struct Progress {
    pub step: u32,
    pub steps: u32,
    pub label: String,
    pub fraction: Option<f32>,
    pub detail: String,
}

/// The answers setup.py would ask for (macOS), from the account and the game settings.
pub struct Answers {
    pub server: String,
    pub resolution: (u32, u32),
    pub window_mode: u32,
    pub dats: Option<String>,
}

pub(crate) fn run_streamed(mut cmd: Command, on_line: &mut dyn FnMut(&str)) -> Result<(), String> {
    let program = format!("{:?}", cmd.get_program());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console for Python, nor for the compilers it starts (they share its
        // hidden one)
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    let mut err = child.stderr.take().unwrap();
    let errs = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    // lines end in \n, and progress bars redraw with \r: both end a line here
    let mut out = child.stdout.take().unwrap();
    let mut buf = [0u8; 4096];
    let mut line = Vec::new();
    let mut tail: Vec<String> = Vec::new();
    loop {
        let n = out.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if b == b'\n' || b == b'\r' {
                if !line.is_empty() {
                    let s = String::from_utf8_lossy(&line).into_owned();
                    on_line(&s);
                    tail.push(s);
                    if tail.len() > 12 {
                        tail.remove(0);
                    }
                    line.clear();
                }
            } else {
                line.push(b);
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let errs = errs.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    let mut lines: Vec<&str> = tail.iter().map(String::as_str).collect();
    lines.extend(errs.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev());
    Err(lines.join("\n").trim().to_string())
}

/// Brings the sources up to date the way this platform got them: a clone is fetched, Windows' tarball
/// of main is downloaded again, and Linux's tarball of the kit's commit is kept (install_linux updates it
/// with the kit, and newer sources would no longer match the kit). Cloning over a tarball's folder fails
/// ("already exists and is not an empty directory"), so only a missing or empty folder is cloned.
pub(crate) fn git(src: &Source, report: &mut dyn FnMut(Progress), step: u32, steps: u32) -> Result<(), String> {
    if !src.owned {
        report(Progress { step, steps, label: "Using the development sources".into(), detail: src.dir.display().to_string(), ..Default::default() });
        return Ok(());
    }
    let has_git = src.dir.join(".git").is_dir();
    if !has_git && (cfg!(windows) || src.dir.join(SOURCE_MARK).is_file()) {
        return fetch_sources(src, report, step, steps);
    }
    if !has_git && src.dir.join(COMMIT_STAMP).is_file() {
        report(Progress { step, steps, label: "Using the installed sources".into(), detail: src.dir.display().to_string(), ..Default::default() });
        return Ok(());
    }
    let mut cmd = Command::new("git");
    if has_git {
        report(Progress { step, steps, label: "Updating the sources".into(), ..Default::default() });
        cmd.arg("-C").arg(&src.dir).args(["fetch", "--depth", "1", "origin", BRANCH]);
        run_streamed(cmd, &mut |_| {})?;
        let mut co = Command::new("git");
        co.arg("-C").arg(&src.dir).args(["checkout", "-q", "-B", BRANCH, "FETCH_HEAD"]);
        run_streamed(co, &mut |_| {})
    } else {
        report(Progress { step, steps, label: "Getting the sources".into(), detail: REPO.into(), ..Default::default() });
        if let Some(parent) = src.dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        cmd.args(["clone", "--depth", "1", "--branch", BRANCH, REPO]).arg(&src.dir);
        run_streamed(cmd, &mut |_| {})
    }
}

/// Builds (or rebuilds) the client for the install at `game`, reporting as it goes. Returns where
/// host64 is.
pub fn install(game: &Path, answers: &Answers, report: &mut dyn FnMut(Progress)) -> Result<PathBuf, String> {
    let src = source();
    let (host, dir) = host_for(crate::gamever::host64_build(game).ok().flatten().as_deref());
    if cfg!(target_os = "macos") {
        install_macos(&src, game, answers, dir.as_deref(), report)
    } else if cfg!(target_os = "linux") {
        install_linux(&src, game, report)
    } else {
        install_windows(&src, game, report)
    }
    .map_err(|e| format!("Installing the client failed: {e}"))?;
    Ok(host)
}

/// `dir`: where the app goes, None for setup.py's default (/Applications, else ~/Applications).
fn install_macos(src: &Source, game: &Path, a: &Answers, dir: Option<&Path>, report: &mut dyn FnMut(Progress)) -> Result<(), String> {
    const STEPS: u32 = 11; // ours (tools, sources) then setup.py's nine
    if std::env::consts::ARCH != "aarch64" {
        return Err("FINAL FANTASY XI for Mac needs Apple silicon (M1 or later).".into());
    }
    let clang = || Command::new("xcrun").args(["--find", "clang"]).output().map(|o| o.status.success()).unwrap_or(false);
    if !clang() {
        report(Progress {
            step: 1,
            steps: STEPS,
            label: "Getting Apple's command line tools".into(),
            detail: "A dialog opens: click Install (free, about 1 GB). This carries on when they are in.".into(),
            ..Default::default()
        });
        let _ = Command::new("xcode-select").arg("--install").output();
        while !clang() {
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
    }
    git(src, report, 2, STEPS)?;

    // setup.py prints "[n/9] Step" per step and redraws "  [###...]  42%  detail" for the long ones
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.current_dir(&src.dir).env("FFXI_CALLER_DIR", &src.dir).arg("tools/setup.py").arg("--no-open");
    cmd.arg("--game").arg(game);
    cmd.args(["--server", if a.server.is_empty() { "127.0.0.1" } else { &a.server }]);
    cmd.args(["--resolution", &format!("{}x{}", a.resolution.0, a.resolution.1)]);
    cmd.args(["--window-mode", &a.window_mode.min(3).to_string()]);
    cmd.args(["--dats", a.dats.as_deref().unwrap_or("none")]);
    if let Some(dir) = dir {
        cmd.arg("--install-dir").arg(dir);
    }
    let mut cur = Progress { step: 3, steps: STEPS, label: "Setting up".into(), ..Default::default() };
    let mut failed = String::new();
    let r = run_streamed(cmd, &mut |line| {
        let t = line.trim();
        if let Some((n, label)) = t.strip_prefix('[').and_then(|r| r.split_once(']')).and_then(|(nm, rest)| {
            let (n, _) = nm.split_once('/')?;
            Some((n.parse::<u32>().ok()?, rest.trim().to_string()))
        }) {
            cur = Progress { step: 2 + n, steps: STEPS, label, ..Default::default() };
            report(cur.clone());
        } else if t.starts_with('[') && t.contains('%') {
            // "[#####.....]  42%  detail"
            let after = t.split(']').nth(1).unwrap_or("").trim();
            let (pct, detail) = after.split_once('%').unwrap_or((after, ""));
            if let Ok(p) = pct.trim().parse::<f32>() {
                cur.fraction = Some(p / 100.0);
                cur.detail = detail.trim().to_string();
                report(cur.clone());
            }
        } else if let Some(msg) = t.strip_prefix("FAILED: ") {
            failed = msg.to_string();
        } else if !t.is_empty() {
            cur.detail = t.to_string();
            report(cur.clone());
        }
    });
    match r {
        Ok(()) => Ok(()),
        Err(tail) if !failed.is_empty() => Err(format!("{failed}\n{tail}")),
        Err(tail) => Err(tail),
    }
}

/// Windows: where the toolchain goes, beside the sources.
pub(crate) fn toolchain_dir() -> Option<PathBuf> {
    owned_dir()?.parent().map(|p| p.join("toolchain"))
}

/// Windows: unpacks a .tar.gz into `into` in-process, leaving out the first `strip` folders of each
/// path (not untar()'s system tar: on PATH there may be Git's GNU tar, which takes C:\ for a host).
pub(crate) fn unpack_tar_gz(archive: &Path, into: &Path, strip: usize) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut t = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(f)));
    for entry in t.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        let rel: PathBuf = path.components().skip(strip).collect();
        if rel.as_os_str().is_empty() {
            continue;
        }
        let dst = into.join(&rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // unpack checks the path stays inside `into`
        entry.unpack(&dst).map_err(|e| format!("{}: {e}", rel.display()))?;
    }
    Ok(())
}

/// Puts `new` in `dir`'s place, the old one removed once the new one is there.
pub(crate) fn replace_dir(new: &Path, dir: &Path) -> Result<(), String> {
    let old = dir.with_extension("old");
    let _ = std::fs::remove_dir_all(&old);
    if dir.exists() {
        std::fs::rename(dir, &old).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::rename(new, dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// The toolchain TOOLCHAIN names, downloaded and checked unless it is there already. Returns its folder.
fn ensure_toolchain(report: &mut dyn FnMut(Progress), step: u32, steps: u32) -> Result<PathBuf, String> {
    let dir = toolchain_dir().ok_or("no LOCALAPPDATA")?;
    let have = std::fs::read_to_string(dir.join("toolchain.json")).ok().and_then(|t| {
        let v: serde_json::Value = serde_json::from_str(&t).ok()?;
        v.get("id")?.as_str().map(str::to_string)
    });
    if have.as_deref() == Some(TOOLCHAIN.id) {
        return Ok(dir);
    }
    let label = "Getting the build tools (once, about 120 MB)";
    report(Progress { step, steps, label: label.into(), ..Default::default() });
    let parent = dir.parent().ok_or("no toolchain parent")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let archive = parent.join("toolchain.tar.gz");
    download(TOOLCHAIN.url, &archive, Some(TOOLCHAIN.sha256), &mut |fraction, detail| {
        report(Progress { step, steps, label: label.into(), fraction, detail })
    })?;
    report(Progress { step, steps, label: "Unpacking the build tools".into(), ..Default::default() });
    let new = parent.join("toolchain.new");
    let _ = std::fs::remove_dir_all(&new);
    unpack_tar_gz(&archive, &new, 0)?;
    let _ = std::fs::remove_file(&archive);
    replace_dir(&new, &dir)?;
    Ok(dir)
}

/// Windows: the newest sources as a tarball (no git). What earlier builds left in generated\ and
/// build\ moves into the new tree, so only what changed is translated and compiled again.
fn fetch_sources(src: &Source, report: &mut dyn FnMut(Progress), step: u32, steps: u32) -> Result<(), String> {
    if !src.owned {
        report(Progress { step, steps, label: "Using the development sources".into(), detail: src.dir.display().to_string(), ..Default::default() });
        return Ok(());
    }
    let label = "Getting the sources";
    // XI_SOURCE_TARBALL: another branch's tarball, for trying it before it is on main
    let url = std::env::var("XI_SOURCE_TARBALL").unwrap_or_else(|_| TARBALL_URL.to_string());
    report(Progress { step, steps, label: label.into(), detail: url.clone(), ..Default::default() });
    let parent = src.dir.parent().ok_or("no source parent")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let archive = parent.join("source.tar.gz");
    download(&url, &archive, None, &mut |_, detail| report(Progress { step, steps, label: label.into(), detail, ..Default::default() }))?;
    let new = parent.join("source.new");
    let _ = std::fs::remove_dir_all(&new);
    unpack_tar_gz(&archive, &new, 1)?; // codeload's archive has one top folder, <repo>-<branch>
    let _ = std::fs::remove_file(&archive);
    for keep in ["generated", "build"] {
        let from = src.dir.join(keep);
        if from.is_dir() {
            let to = new.join(keep);
            let _ = std::fs::remove_dir_all(&to);
            std::fs::rename(&from, &to).map_err(|e| format!("{}: {e}", from.display()))?;
        }
    }
    std::fs::write(new.join(SOURCE_MARK), &url).map_err(|e| e.to_string())?;
    replace_dir(&new, &src.dir)
}

fn install_windows(src: &Source, game: &Path, report: &mut dyn FnMut(Progress)) -> Result<(), String> {
    const STEPS: u32 = 4;
    let tools = ensure_toolchain(report, 1, STEPS)?;
    fetch_sources(src, report, 2, STEPS)?;
    let python = tools.join("python").join("python.exe");
    let command = |args: &[&str]| {
        let mut cmd = Command::new(&python);
        cmd.current_dir(&src.dir)
            .arg("-u")
            .args(args)
            .env("LLVM_MINGW", tools.join("llvm-mingw"))
            .env("SDL3_DIR", tools.join("sdl3"))
            .env("FFXI_PROGRESS", "1")
            .env("PYTHONUTF8", "1");
        cmd
    };

    report(Progress { step: 3, steps: STEPS, label: "Finding the game".into(), detail: game.display().to_string(), ..Default::default() });
    let mut prep = command(&["tools/prepare.py", "--game"]);
    prep.arg(game);
    run_streamed(prep, &mut |_| {})?;

    // build_mingw.py: "> recomp.py ..." while translating, then "compiling n of m" per group with
    // "@progress i n" after each file
    let label = "Translating and compiling the game's code";
    let mut cur = Progress { step: 4, steps: STEPS, label: label.into(), ..Default::default() };
    report(cur.clone());
    run_streamed(command(&["tools/build_mingw.py", "host64", "--out", "build"]), &mut |line| {
        let t = line.trim();
        if let Some((i, n)) = t.strip_prefix("@progress ").and_then(|r| r.split_once(' ')) {
            if let (Ok(i), Ok(n)) = (i.parse::<f32>(), n.parse::<f32>()) {
                cur.fraction = Some(i / n.max(1.0));
                report(cur.clone());
            }
        } else if let Some(rest) = t.strip_prefix("compiling ") {
            cur.detail = format!("compiling {rest}");
            cur.fraction = Some(0.0);
            report(cur.clone());
        } else if let Some(rest) = t.strip_prefix("> ") {
            // the script a Python line runs (recomp.py), else the program (clang++, llvm-windres)
            let mut words = rest.split_whitespace();
            let what = words.clone().find(|w| w.ends_with(".py")).or(words.next()).unwrap_or("");
            cur.detail = Path::new(what).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            cur.fraction = None;
            report(cur.clone());
        }
    })
}

/* --- Linux: zig, the kit and the kit's sources --------------------------------------------------------- */

/// the file in a tarball's sources that names the commit they are
const COMMIT_STAMP: &str = ".xi-commit";
const SOURCE_TARBALL: &str = "https://github.com/ff-on-anything/xi-on-anything/archive";
const ZIG_VERSION: &str = "0.14.1";

/// What the Linux client is built from on one arch. xi-on-anything's tools/linux/kit.sh makes a kit
/// per arch, republished with each change under the kit-linux tag.
struct LinuxArch {
    kit: &'static str,
    /// the kit's kit.json, published beside it, so its version can be read without the 28 MB tarball
    kit_json: &'static str,
    zig: &'static str,
    zig_sha256: &'static str,
    /// the glibc the kit was built against (kit.sh), and so the client
    zig_target: &'static str,
    capstone: (&'static str, &'static str),
}

const LINUX_X86_64: LinuxArch = LinuxArch {
    kit: "https://github.com/ff-on-anything/xi-on-anything/releases/download/kit-linux/xi-kit-linux-x86_64.tar.gz",
    kit_json: "https://github.com/ff-on-anything/xi-on-anything/releases/download/kit-linux/kit.json",
    zig: "https://ziglang.org/download/0.14.1/zig-x86_64-linux-0.14.1.tar.xz",
    zig_sha256: "24aeeec8af16c381934a6cd7d95c807a8cb2cf7df9fa40d359aa884195c4716c",
    zig_target: "x86_64-linux-gnu.2.35",
    capstone: (
        "https://files.pythonhosted.org/packages/15/3e/3a4f45dd4eda6fc8051f76bf3ed50ead6040d827000371211fbaaf057625/capstone-5.0.7-py3-none-manylinux_2_17_x86_64.manylinux2014_x86_64.whl",
        "b809a9654844ce0d35099121a851ddd2ab2689df1ff6687037babcedcaae6391",
    ),
};

const LINUX_AARCH64: LinuxArch = LinuxArch {
    kit: "https://github.com/ff-on-anything/xi-on-anything/releases/download/kit-linux/xi-kit-linux-aarch64.tar.gz",
    kit_json: "https://github.com/ff-on-anything/xi-on-anything/releases/download/kit-linux/kit-aarch64.json",
    zig: "https://ziglang.org/download/0.14.1/zig-aarch64-linux-0.14.1.tar.xz",
    zig_sha256: "f7a654acc967864f7a050ddacfaa778c7504a0eca8d2b678839c21eea47c992b",
    zig_target: "aarch64-linux-gnu.2.35",
    capstone: (
        "https://files.pythonhosted.org/packages/7d/32/084419edcd9a3efaadf5c22166de625090fae833aad0672ddd9fa436d1e2/capstone-5.0.7-py3-none-manylinux_2_17_aarch64.manylinux2014_aarch64.whl",
        "c58546c814567c95e4b9a63bdb8624c960cb8508855c7c767d5f108d7bc09ce2",
    ),
};

/// This machine's, or None on an arch with no kit.
fn linux_arch() -> Option<&'static LinuxArch> {
    match std::env::consts::ARCH {
        "x86_64" => Some(&LINUX_X86_64),
        "aarch64" => Some(&LINUX_AARCH64),
        _ => None,
    }
}

/// what the translation needs (xi-on-anything's tools/setup.py PACKAGES) besides capstone, whose
/// wheel is per arch (LinuxArch), as wheels for any python3
const WHEELS: [(&str, &str); 1] = [
    (
        "https://files.pythonhosted.org/packages/54/16/12b82f791c7f50ddec566873d5bdd245baa1491bac11d15ffb98aecc8f8b/pefile-2024.8.26-py3-none-any.whl",
        "76f8b485dcd3b1bb8166f1128d395fa3d87af26360c2358fb75b80019b957c6f",
    ),
];

/// url into dest, reporting how much has come; checked against sha256 when given
pub(crate) fn download(url: &str, dest: &Path, sha256: Option<&str>, on: &mut dyn FnMut(Option<f32>, String)) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(20))).build().into();
    let mut r = agent.get(url).call().map_err(|e| format!("{url}: {e}"))?;
    let total: Option<u64> = r.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse().ok());
    let tmp = dest.with_extension("part");
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut body = r.body_mut().as_reader();
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let (mut got, mut last) = (0u64, Instant::now());
    loop {
        let n = body.read(&mut buf).map_err(|e| format!("{url}: {e}"))?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        hash.update(&buf[..n]);
        got += n as u64;
        if last.elapsed() > Duration::from_millis(200) {
            last = Instant::now();
            on(total.map(|t| got as f32 / t as f32), format!("{:.0} of {} MB", got as f64 / 1e6, total.map_or("?".into(), |t| format!("{:.0}", t as f64 / 1e6))));
        }
    }
    drop(f);
    if let Some(want) = sha256 {
        let have = hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
        if have != want {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("{url}: the download is not what it should be (SHA-256 {have})"));
        }
    }
    std::fs::rename(&tmp, dest).map_err(|e| e.to_string())
}

/// the system's tar (GNU tar or bsdtar: both are on SteamOS) unpacking archive into dir
pub(crate) fn untar(archive: &Path, dir: &Path, strip: bool) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut cmd = system("tar");
    cmd.arg("-xf").arg(archive).arg("-C").arg(dir);
    if strip {
        cmd.arg("--strip-components=1");
    }
    run_streamed(cmd, &mut |_| {})
}

/// A program of the system's (tar, python3, the game, steam), without what the AppImage's AppRun set
/// for the launcher alone: PYTHONHOME and PYTHONPATH inside the AppImage (the system's python3 cannot
/// start with them), and the AppImage's folders in LD_LIBRARY_PATH and PATH (its own libraries: the
/// system's xz, say, cannot load the AppImage's older liblzma). What else is there, Steam's Game Mode
/// runtime and overlay among it, stays.
pub fn system(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    let roots = appimage_roots();
    if roots.is_empty() {
        return cmd;
    }
    for var in ["PYTHONHOME", "PYTHONPATH", "PYTHONDONTWRITEBYTECODE"] {
        cmd.env_remove(var);
    }
    for var in ["LD_LIBRARY_PATH", "PATH"] {
        if let Some(value) = std::env::var_os(var) {
            let kept: Vec<PathBuf> = std::env::split_paths(&value)
                .filter(|p| !p.as_os_str().is_empty() && !roots.iter().any(|r| p.starts_with(r)))
                .collect();
            match std::env::join_paths(kept) {
                Ok(v) if !v.is_empty() => cmd.env(var, v),
                _ => cmd.env_remove(var),
            };
        }
    }
    cmd
}

/// Where the running AppImage is mounted (or unpacked): none when the launcher is not one. APPDIR
/// alone is not enough: a launcher restarted after updating itself inherits the old one's APPDIR
/// (AppRun keeps one that is set), while its AppRun adds the new mount to LD_LIBRARY_PATH; the
/// folder this program runs from (<mount>/usr/bin) says which mount it is.
fn appimage_roots() -> Vec<PathBuf> {
    if std::env::var_os("APPIMAGE").is_none() && std::env::var_os("APPDIR").is_none() {
        return Vec::new();
    }
    let mut roots: Vec<PathBuf> = std::env::var_os("APPDIR").filter(|d| !d.is_empty()).map(PathBuf::from).into_iter().collect();
    let mount = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.parent()?.parent()?.to_path_buf()));
    if let Some(mount) = mount.filter(|m| m.parent().is_some()) {
        roots.push(mount);
    }
    roots.retain(|r| r.parent().is_some()); // never "/": that would be every folder
    roots
}

/// a python3 that can run the translation (3.9 or later); when there is none, what each one said
pub(crate) fn python3() -> Result<PathBuf, String> {
    let mut tried = Vec::new();
    for p in ["/usr/bin/python3", "/usr/local/bin/python3", "python3"] {
        match system(p).args(["-c", "import sys; print(sys.version.split()[0]); sys.exit(0 if sys.version_info >= (3, 9) else 1)"]).output() {
            Ok(o) if o.status.success() => return Ok(PathBuf::from(p)),
            Ok(o) => {
                let said = [o.stdout, o.stderr].concat();
                let said = String::from_utf8_lossy(&said);
                tried.push(format!("{p}: {}", said.trim().lines().last().unwrap_or("exited with an error")));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tried.push(format!("{p}: {e}")),
        }
    }
    let why = if tried.is_empty() { "none found".to_string() } else { tried.join("; ") };
    Err(format!("No Python 3.9 or later on this system ({why}). SteamOS has one; elsewhere install python3."))
}

fn install_linux(src: &Source, game: &Path, report: &mut dyn FnMut(Progress)) -> Result<(), String> {
    const STEPS: u32 = 6;
    let arch = linux_arch().ok_or("FINAL FANTASY XI for Linux needs an x86_64 or aarch64 machine.")?;
    let root = linux_root().ok_or("no home folder")?;
    let tools = root.join("tools");
    let python = python3()?;

    // 1. zig, the compiler
    let zig_dir = tools.join(format!("zig-{}-linux-{ZIG_VERSION}", std::env::consts::ARCH));
    let zig = zig_dir.join("zig");
    if !zig.is_file() {
        let label = "Getting the compiler (zig, about 50 MB)";
        report(Progress { step: 1, steps: STEPS, label: label.into(), ..Default::default() });
        let tarball = tools.join("zig.tar.xz");
        download(arch.zig, &tarball, Some(arch.zig_sha256), &mut |f, d| {
            report(Progress { step: 1, steps: STEPS, label: label.into(), fraction: f, detail: d });
        })?;
        untar(&tarball, &tools, false)?;
        let _ = std::fs::remove_file(&tarball);
    }

    // 2. capstone and pefile for the system's python3, unpacked from their wheels
    let site = tools.join("python");
    let have_wheels = system(&python)
        .env("PYTHONPATH", &site)
        .args(["-c", "import capstone, pefile"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !have_wheels {
        report(Progress { step: 2, steps: STEPS, label: "Getting the translator's Python packages".into(), ..Default::default() });
        for (url, sha) in std::iter::once(arch.capstone).chain(WHEELS) {
            let whl = tools.join(url.rsplit('/').next().unwrap_or("package.whl"));
            download(url, &whl, Some(sha), &mut |_, _| {})?;
            let mut unzip = system(&python);
            unzip.args(["-m", "zipfile", "-e"]).arg(&whl).arg(&site);
            run_streamed(unzip, &mut |_| {})?;
            let _ = std::fs::remove_file(&whl);
        }
    }

    // 3. the kit, and 4. the sources of its commit
    let label = "Getting the client's prebuilt parts";
    report(Progress { step: 3, steps: STEPS, label: label.into(), ..Default::default() });
    let kit = root.join("kit");
    let kit_tar = root.join("kit.tar.gz");
    download(arch.kit, &kit_tar, None, &mut |f, d| {
        report(Progress { step: 3, steps: STEPS, label: label.into(), fraction: f, detail: d });
    })?;
    let _ = std::fs::remove_dir_all(&kit);
    untar(&kit_tar, &kit, false)?;
    let _ = std::fs::remove_file(&kit_tar);
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(kit.join("kit.json")).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let commit = manifest.get("commit").and_then(|c| c.as_str()).ok_or("the kit names no commit")?.to_string();
    let have = std::fs::read_to_string(src.dir.join(COMMIT_STAMP)).unwrap_or_default();
    if src.owned && have.trim() != commit {
        let label = "Getting the sources";
        report(Progress { step: 4, steps: STEPS, label: label.into(), detail: commit[..12.min(commit.len())].into(), ..Default::default() });
        let tarball = root.join("source.tar.gz");
        download(&format!("{SOURCE_TARBALL}/{commit}.tar.gz"), &tarball, None, &mut |f, d| {
            report(Progress { step: 4, steps: STEPS, label: label.into(), fraction: f, detail: d });
        })?;
        // the build folder and the translation stay (they are rebuilt as needed); the rest is the commit's
        let fresh = root.join("source.new");
        let _ = std::fs::remove_dir_all(&fresh);
        untar(&tarball, &fresh, true)?;
        let _ = std::fs::remove_file(&tarball);
        for keep in ["build", "generated"] {
            if src.dir.join(keep).exists() {
                let _ = std::fs::rename(src.dir.join(keep), fresh.join(keep));
            }
        }
        let _ = std::fs::remove_dir_all(&src.dir);
        std::fs::rename(&fresh, &src.dir).map_err(|e| e.to_string())?;
        std::fs::write(src.dir.join(COMMIT_STAMP), &commit).map_err(|e| e.to_string())?;
    }

    // 5. the game's DLLs unpacked, and 6. translated, compiled and linked against the kit
    let env = |cmd: &mut Command| {
        let z = zig.display().to_string();
        cmd.current_dir(&src.dir)
            .env("PYTHONPATH", &site)
            .env("XI_CC", format!("{z} cc -target {}", arch.zig_target))
            .env("XI_CXX", format!("{z} c++ -target {}", arch.zig_target))
            .env("ZIG_GLOBAL_CACHE_DIR", tools.join("zig-cache"))
            .env("FFXI_PROGRESS", "1");
    };
    report(Progress { step: 5, steps: STEPS, label: "Finding the game".into(), detail: game.display().to_string(), ..Default::default() });
    let mut prep = system(&python);
    prep.args(["tools/build_posix.py", "prepare", "--game"]).arg(game);
    env(&mut prep);
    run_streamed(prep, &mut |_| {})?;

    let label = "Translating and compiling the game's code (a while: once per game update)";
    report(Progress { step: 6, steps: STEPS, label: label.into(), ..Default::default() });
    let mut build = system(&python);
    build.args(["tools/build_posix.py", "host64", "--game"]).arg(game).arg("--kit").arg(&kit);
    env(&mut build);
    let mut detail = String::new();
    run_streamed(build, &mut |line| {
        let t = line.trim();
        // FFXI_PROGRESS: "@phase name", "@progress n total"
        if let Some(p) = t.strip_prefix("@phase ") {
            detail = p.to_string();
            report(Progress { step: 6, steps: STEPS, label: label.into(), detail: detail.clone(), ..Default::default() });
        } else if let Some((n, total)) = t.strip_prefix("@progress ").and_then(|r| r.split_once(' ')) {
            if let (Ok(n), Ok(total)) = (n.parse::<f32>(), total.parse::<f32>()) {
                report(Progress { step: 6, steps: STEPS, label: label.into(), fraction: Some(n / total.max(1.0)), detail: detail.clone() });
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_is_found() {
        // a development machine has the checkout beside this repository; anywhere else, the
        // launcher's own folder
        let s = source();
        assert!(!s.dir.as_os_str().is_empty());
    }

    #[test]
    fn stamp_is_in_the_apps_resources_or_beside_host64() {
        let dir = std::env::temp_dir().join(format!("xi-stamp-{}", std::process::id()));
        let app = dir.join("Final Fantasy XI.app/Contents");
        std::fs::create_dir_all(app.join("MacOS")).unwrap();
        std::fs::create_dir_all(app.join("Resources")).unwrap();
        std::fs::write(app.join("Resources/runtime.json"), r#"{"version":"0.2.0","build":"2026-09-03"}"#).unwrap();
        std::fs::write(dir.join("runtime.json"), r#"{"version":"0.1.0"}"#).unwrap();
        let v = |s: Option<serde_json::Value>| s.and_then(|s| s["version"].as_str().map(str::to_string));
        assert_eq!(v(stamp(&app.join("MacOS/Final Fantasy XI"))).as_deref(), Some("0.2.0"));
        assert_eq!(v(stamp(&dir.join("host64"))).as_deref(), Some("0.1.0"));
        assert!(stamp(&dir.join("nowhere/host64")).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A phone build over Linux's tarball sources keeps them, rather than cloning into the folder
    /// (git refuses: "already exists and is not an empty directory").
    #[test]
    #[cfg(not(windows))]
    fn git_keeps_kit_tarball_sources() {
        let dir = std::env::temp_dir().join(format!("xi-kit-src-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(COMMIT_STAMP), "abc").unwrap();
        std::fs::write(dir.join("README.md"), "").unwrap();
        let src = Source { dir: dir.clone(), owned: true };
        let mut labels = vec![];
        git(&src, &mut |p| labels.push(p.label), 1, 1).unwrap();
        assert_eq!(labels, ["Using the installed sources"]);
        assert!(!dir.join(".git").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn manifest_reads_version_and_min_launcher() {
        let m = parse_manifest(r#"{"format":"xi-runtime/1","version":"0.3.1","min_launcher":"0.1.1"}"#).unwrap();
        assert_eq!((m.version.as_str(), m.min_launcher.as_deref()), ("0.3.1", Some("0.1.1")));
        assert!(parse_manifest(r#"{"format":"xi-runtime/1"}"#).is_none());
    }

    #[test]
    fn kit_manifest_reads_its_runtime() {
        let kit = r#"{"commit":"ad3cfc4","runtime":{"format":"xi-runtime/1","version":"0.2.56","min_launcher":"0.2.11"},"libs":[]}"#;
        let m = parse_kit_manifest(kit).unwrap();
        assert_eq!((m.version.as_str(), m.min_launcher.as_deref()), ("0.2.56", Some("0.2.11")));
        assert!(parse_kit_manifest(r#"{"commit":"ad3cfc4"}"#).is_none());
    }

    /// the old data folder is renamed only when the new one is missing
    #[test]
    fn migrates_old_data_folder() {
        let base = std::env::temp_dir().join(format!("xi-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(migrate_in(&base), None);
        std::fs::create_dir_all(base.join(OLD_DATA_DIR).join("FFXI")).unwrap();
        assert!(migrate_in(&base).unwrap().contains("renamed"));
        assert!(base.join(DATA_DIR).join("FFXI").is_dir() && !base.join(OLD_DATA_DIR).exists());
        // both there: neither is touched
        std::fs::create_dir_all(base.join(OLD_DATA_DIR)).unwrap();
        assert!(migrate_in(&base).unwrap().contains("both"));
        assert!(base.join(OLD_DATA_DIR).is_dir() && base.join(DATA_DIR).join("FFXI").is_dir());
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// the published kit's version, as Linux asks for it
    #[test]
    #[ignore = "asks GitHub"]
    fn kit_manifest_is_published() {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(5))).build().into();
        assert!(kit_manifest(&agent).is_some());
    }

    /// main's version through its newest commit, as Play asks for it
    #[test]
    #[ignore = "asks GitHub"]
    fn manifest_from_mains_commit() {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(5))).build().into();
        let sha = main_sha(&agent).expect("main's commit");
        let m = main_manifest(&agent).expect("main's runtime.json");
        let at = parse_manifest(&get_text(&agent, &MANIFEST_AT.replace("{}", &sha), "*/*").unwrap()).unwrap();
        assert_eq!(m.version, at.version);
    }

    /// The whole Windows install, as a player's first one: the published toolchain and the sources
    /// downloaded into a fresh LOCALAPPDATA (XI_TEST_LOCALAPPDATA; keep it short, Windows paths are
    /// limited), then the client built for the game at XI_TEST_GAME. Downloads ~120 MB and compiles for
    /// minutes, so only when asked:
    ///   cargo test windows_install -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn windows_install() {
        let root = PathBuf::from(std::env::var("XI_TEST_LOCALAPPDATA").expect("XI_TEST_LOCALAPPDATA"));
        let game = PathBuf::from(std::env::var("XI_TEST_GAME").expect("XI_TEST_GAME"));
        std::env::set_var("LOCALAPPDATA", &root);
        // marked as the launcher's, so source() doesn't pick a development checkout beside this repository
        let src = root.join(DATA_DIR).join("source");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join(SOURCE_MARK), "").unwrap();
        assert!(source().owned);
        let answers = Answers { server: String::new(), resolution: (1920, 1080), window_mode: 0, dats: None };
        let mut last = (0, String::new());
        let host = install(&game, &answers, &mut |p| {
            if (p.step, &p.label) != (last.0, &last.1) {
                println!("[{}/{}] {}", p.step, p.steps, p.label);
                last = (p.step, p.label.clone());
            }
        })
        .unwrap();
        assert_eq!(host, src.join("build").join("host64.exe"));
        assert!(host.exists() && src.join("build").join("SDL3.dll").exists());
        assert!(root.join(DATA_DIR).join("toolchain").join("toolchain.json").exists());
        let st = status(&game);
        assert!(st.has_host && st.built_for == st.install_build, "{:?} {:?}", st.built_for, st.install_build);
    }
}
