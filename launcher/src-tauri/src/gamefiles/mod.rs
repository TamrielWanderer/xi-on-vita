//! Installing the game's own files: FINAL FANTASY XI and the PlayOnline Viewer, from Square Enix's
//! installer set (FFXIFullSetup_US.part1.exe, then part2.rar to part5.rar), either a copy the player
//! already has or one the launcher downloads from Square Enix.
//!
//! Nothing of Square Enix's is run. The set is a RAR5 archive (rar5.rs) holding two Windows
//! Installer packages; the packages' tables say where each file goes (msi.rs) and their cabinets
//! hold the files (cab.rs). Each cabinet is unpacked as it comes out of the archive, so they never
//! touch the disk: what is written is the game itself, about 14.7 GB, checked against the sizes and
//! MD5s the packages list.
//!
//! The install root is what the packages call INSTALLDIR (Program Files' "PlayOnline" on Windows):
//! the game ends up in <root>/SquareEnix/FINAL FANTASY XI, the Viewer beside it.

pub mod cab;
pub mod msi;
pub mod rar5;

use crate::installer::Progress;
use md5::{Digest, Md5};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::time::Duration;

const GAME_MSI: &str = "FINAL_FANTASY_XI.msi";
const VIEWER_MSI: &str = "PlayOnlineViewer.msi";
/// in the install root while an install is under way: an install that stopped is redone over it
const MARK: &str = ".xi-installing";

/// One volume of the set Square Enix publishes on PlayOnline's download page
/// (https://www.playonline.com/ff11us/download/media/install_win.html), with its size and MD5 (its
/// ETag there, and checked against a copy).
pub struct Part {
    pub name: &'static str,
    pub size: u64,
    pub md5: &'static str,
}

pub const DOWNLOAD_BASE: &str = "https://gdl.square-enix.com/ffxi/download/us/";
pub const PARTS: [Part; 5] = [
    Part { name: "FFXIFullSetup_US.part1.exe", size: 1_610_626_088, md5: "b6bf91904599777f3ff3cfe63c0419e2" },
    Part { name: "FFXIFullSetup_US.part2.rar", size: 1_610_612_736, md5: "3dc3a25d20b86de299bd003917ede236" },
    Part { name: "FFXIFullSetup_US.part3.rar", size: 1_610_612_736, md5: "b8ae47380a27f7bd07294e8ea720ade7" },
    Part { name: "FFXIFullSetup_US.part4.rar", size: 1_610_612_736, md5: "64407328b60bd4e178d137cb7a74caeb" },
    Part { name: "FFXIFullSetup_US.part5.rar", size: 1_291_746_416, md5: "7105cd7b7886a0d7e3e1f82f65e0dc0d" },
];

/// Where the launcher installs the game unless told otherwise: ~/Games/PlayOnline; on Android,
/// PlayOnline in the app's own folder on shared storage (no permission needed).
pub fn default_root() -> PathBuf {
    #[cfg(target_os = "android")]
    if let Some(dir) = crate::android_game::external_files_dir() {
        return dir.join("PlayOnline");
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    home.join("Games").join("PlayOnline")
}

/// Where the game's folder is under an install root.
pub fn game_dir(root: &Path) -> PathBuf {
    root.join("SquareEnix").join("FINAL FANTASY XI")
}

/// Where the launcher keeps a downloaded set: beside the install root.
pub fn default_download_dir(root: &Path) -> PathBuf {
    root.parent().unwrap_or(root).join("FFXI installer")
}

/// The set's first volume in `dir`: FFXIFullSetup_US.part1.exe, or another "*.part1.exe" or
/// "*.part1.rar" (part01 and so on too). `dir` may be that file itself.
pub fn first_volume(dir: &Path) -> Option<PathBuf> {
    if dir.is_file() {
        return Some(dir.to_path_buf());
    }
    let is_first = |name: &str| {
        let n = name.to_ascii_lowercase();
        let Some(at) = n.rfind(".part") else { return false };
        let rest = &n[at + 5..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse::<u32>().ok() == Some(1) && (rest.ends_with(".exe") || rest.ends_with(".rar"))
    };
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(is_first))
        .collect();
    // Square Enix's own name first
    found.sort_by_key(|p| !p.file_name().is_some_and(|n| n == PARTS[0].name));
    found.into_iter().next()
}

/// Checks that `first` starts FINAL FANTASY XI's installer set, all of it there. Returns its volumes.
pub fn inspect(first: &Path) -> Result<Vec<String>, String> {
    let a = rar5::Archive::open(first)?;
    if !a.entries().iter().any(|e| e.name.ends_with(GAME_MSI)) {
        return Err(format!("{} is not FINAL FANTASY XI's installer (it has no {GAME_MSI}).", first.display()));
    }
    if a.volumes().len() != PARTS.len() {
        return Err(format!("The installer has {} parts of {}: put them all in one folder.", a.volumes().len(), PARTS.len()));
    }
    Ok(a.volumes().iter().map(|v| v.display().to_string()).collect())
}

/// Installs the game and the Viewer from the set `first` starts into `root`. Returns the game's
/// folder. Its steps are first_step to first_step + 3 of `steps` (a download may come before).
///
/// `consume`: the set is the launcher's own download, which goes volume by volume as soon as
/// nothing still to unpack is in it (with its .checked mark, so a later install downloads it again).
/// The set and the game never take their full room at once: 7.7 GB and 14.7 GB peak at about
/// 16.5 GB rather than 22.4 GB, which on a phone is the difference. A set the player brought is
/// theirs, and stays.
pub fn install(first: &Path, root: &Path, first_step: u32, steps: u32, consume: bool, report: &mut dyn FnMut(Progress)) -> Result<PathBuf, String> {
    let game = game_dir(root);
    let mark = root.join(MARK);
    if game.join("FFXiMain.dll").exists() && !mark.exists() {
        return Err(format!("There is a game in {} already.", game.display()));
    }
    let step = |n: u32, label: &str| Progress { step: first_step + n, steps, label: label.into(), ..Default::default() };
    report(step(0, "Reading the installer"));
    let archive = rar5::Archive::open(first)?;
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    std::fs::write(&mark, b"").map_err(|e| format!("{}: {e}", mark.display()))?;

    // the two packages, small, into a work folder
    let work = root.join(".xi-setup");
    let packages = archive.extract(&work, &|e| e.name.ends_with(GAME_MSI) || e.name.ends_with(VIEWER_MSI), &mut |_, _, _| {})?;
    let find = |want: &str| packages.iter().find(|p| p.ends_with(want)).cloned().ok_or(format!("the installer has no {want}"));
    let (game_msi, viewer_msi) = (find(GAME_MSI)?, find(VIEWER_MSI)?);
    let game_pkg = msi::read(&game_msi, root)?;
    let viewer_pkg = msi::read(&viewer_msi, root)?;
    let total = (game_pkg.bytes() + viewer_pkg.bytes()).max(1);
    let mut done = 0u64;

    // the game: each cabinet beside its package in the archive, streamed out of it
    let label = "Installing FINAL FANTASY XI";
    let msi_dir = archive_dir(&archive, GAME_MSI);
    let mut cabs = Vec::new();
    for cab_name in &game_pkg.cabinets {
        let entry = archive
            .entries()
            .iter()
            .find(|e| !e.dir && archive_dir_of(&e.name) == msi_dir && file_name(&e.name).eq_ignore_ascii_case(cab_name))
            .ok_or_else(|| format!("the installer has no {cab_name}"))?;
        cabs.push((cab_name, entry));
    }
    let mut gone = vec![false; archive.volumes().len()];
    for (i, (cab_name, entry)) in cabs.iter().enumerate() {
        let base = done;
        let written = stream_cab(&archive, entry, &game_pkg, &mut |n| {
            report(Progress { fraction: Some((base + n) as f32 / total as f32), detail: (*cab_name).clone(), ..step(1, label) })
        })?;
        done += verify(&written, &game_pkg)?;
        if consume {
            // a volume no cabinet still to come reads from (the packages came out first)
            let needed: std::collections::HashSet<usize> = cabs[i + 1..].iter().flat_map(|(_, e)| archive.volumes_of(e)).collect();
            for (v, path) in archive.volumes().iter().enumerate() {
                if !gone[v] && !needed.contains(&v) && archive.volumes_of(entry).any(|u| u >= v) {
                    let _ = std::fs::remove_file(checked_mark(path));
                    let _ = std::fs::remove_file(path);
                    gone[v] = true;
                }
            }
        }
    }
    // the Viewer: its cabinet is inside its package
    let label = "Installing the PlayOnline Viewer";
    for cab_name in &viewer_pkg.cabinets {
        let name = cab_name.strip_prefix('#').ok_or_else(|| format!("{VIEWER_MSI}: {cab_name} is not inside it"))?;
        let base = done;
        let written = msi::with_stream(&viewer_msi, name, |r| {
            let place = &mut |f: &cab::CabFile| viewer_pkg.files.get(&f.name).map(|t| t.path.clone());
            cab::extract(std::io::BufReader::with_capacity(1 << 20, r), place, &mut |n| {
                report(Progress { fraction: Some((base + n) as f32 / total as f32), detail: name.into(), ..step(2, label) })
            })
        })?;
        done += verify(&written, &viewer_pkg)?;
    }

    report(step(3, "Checking the install"));
    for pkg in [&game_pkg, &viewer_pkg] {
        if let Some(t) = pkg.files.values().find(|t| !t.path.is_file()) {
            return Err(format!("{} was not in the installer", t.path.display()));
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_file(&mark);
    Ok(game)
}

fn file_name(entry: &str) -> &str {
    entry.rsplit('/').next().unwrap_or(entry)
}

fn archive_dir_of(entry: &str) -> &str {
    entry.rsplit_once('/').map_or("", |(d, _)| d)
}

fn archive_dir<'a>(a: &'a rar5::Archive, file: &str) -> &'a str {
    a.entries().iter().find(|e| e.name.ends_with(file)).map_or("", |e| archive_dir_of(&e.name))
}

/// Each file unpacked as big as the package says and, where it lists one, with its MD5. Returns
/// the bytes written.
fn verify(written: &[cab::Written], pkg: &msi::Package) -> Result<u64, String> {
    let mut bytes = 0;
    for w in written {
        let Some(t) = pkg.files.get(&w.name) else { continue };
        let size = w.path.metadata().map_err(|e| format!("{}: {e}", w.path.display()))?.len();
        if size != t.size {
            return Err(format!("{}: {size} bytes, should be {}", w.path.display(), t.size));
        }
        if t.md5.is_some_and(|m| m != w.md5) {
            return Err(format!("{}: damaged (its MD5 is not the installer's)", w.path.display()));
        }
        bytes += size;
    }
    Ok(bytes)
}

/// One cabinet from the archive, unpacked as it is decoded: the decoder on a thread of its own
/// writing into a pipe the cabinet reader reads.
fn stream_cab(archive: &rar5::Archive, entry: &rar5::Entry, pkg: &msi::Package, progress: &mut dyn FnMut(u64)) -> Result<Vec<cab::Written>, String> {
    let (tx, rx) = sync_channel::<Vec<u8>>(16);
    std::thread::scope(|s| {
        let decoder = s.spawn(move || {
            let mut w = PipeWriter { tx, buf: Vec::with_capacity(PIPE_CHUNK) };
            archive.unpack(entry, &mut w, &mut |_| {})?;
            w.flush().map_err(|e| e.to_string())
        });
        let reader = PipeReader { rx, cur: Vec::new(), at: 0 };
        let got = cab::extract(reader, &mut |f| pkg.files.get(&f.name).map(|t| t.path.clone()), progress);
        // the reader is gone now: a decoder still writing stops at its next chunk
        let decoded = decoder.join().unwrap_or_else(|_| Err("the decoder stopped".into()));
        // a damaged archive shows in the cabinet as one that ends early: the decoder's error says why
        match (decoded, got) {
            (Err(e), _) if !e.contains(PIPE_CLOSED) => Err(e),
            (_, got) => got,
        }
    })
}

const PIPE_CHUNK: usize = 1 << 20;
const PIPE_CLOSED: &str = "pipe closed";

struct PipeWriter {
    tx: SyncSender<Vec<u8>>,
    buf: Vec<u8>,
}

impl Write for PipeWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        if self.buf.len() >= PIPE_CHUNK {
            self.flush()?;
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::replace(&mut self.buf, Vec::with_capacity(PIPE_CHUNK));
        self.tx.send(chunk).map_err(|_| std::io::Error::other(PIPE_CLOSED))
    }
}

struct PipeReader {
    rx: Receiver<Vec<u8>>,
    cur: Vec<u8>,
    at: usize,
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.cur.len() {
            match self.rx.recv() {
                Ok(next) => (self.cur, self.at) = (next, 0),
                Err(_) => return Ok(0), // the writer is done
            }
        }
        let n = out.len().min(self.cur.len() - self.at);
        out[..n].copy_from_slice(&self.cur[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/* --- downloading the set --------------------------------------------------------------------- */

/// Downloads the set into `dir`, carrying on from where an earlier download stopped, each volume
/// checked against its size and MD5. Returns the first volume. Steps 1 to 5 of `steps`.
pub fn download(dir: &Path, steps: u32, report: &mut dyn FnMut(Progress)) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let total: u64 = PARTS.iter().map(|p| p.size).sum();
    let mut before = 0u64;
    for (i, part) in PARTS.iter().enumerate() {
        let label = format!("Downloading the game ({} of {})", i + 1, PARTS.len());
        let step = i as u32 + 1;
        let path = dir.join(part.name);
        let checked = checked_mark(&path);
        if !(checked.is_file() && path.metadata().map(|m| m.len()).ok() == Some(part.size)) {
            let mut tries = 0;
            loop {
                let base = before;
                let r = fetch(part, &path, &mut |got| {
                    report(Progress {
                        step,
                        steps,
                        label: label.clone(),
                        fraction: Some((base + got) as f32 / total as f32),
                        detail: format!("{:.1} of {:.1} GB", (base + got) as f64 / 1e9, total as f64 / 1e9),
                    })
                });
                match r {
                    Ok(()) => break,
                    Err(Fetch::Again(e)) if tries < 5 => {
                        tries += 1;
                        report(Progress { step, steps, label: label.clone(), detail: format!("{e}; trying again"), ..Default::default() });
                        std::thread::sleep(Duration::from_secs(2 << tries));
                    }
                    Err(Fetch::Again(e) | Fetch::Fail(e)) => return Err(e),
                }
            }
            report(Progress { step, steps, label: format!("Checking the download ({} of {})", i + 1, PARTS.len()), ..Default::default() });
            let md5 = md5_of(&path)?;
            if md5 != part.md5 {
                let _ = std::fs::remove_file(&path);
                return Err(format!("{}: the download is damaged (MD5 {md5}); it has been removed, try again", part.name));
            }
            std::fs::write(&checked, md5).map_err(|e| e.to_string())?;
        }
        before += part.size;
    }
    Ok(dir.join(PARTS[0].name))
}

/// Beside a downloaded volume: its MD5, written once it checked out.
fn checked_mark(volume: &Path) -> PathBuf {
    let name = volume.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    volume.with_file_name(format!("{name}.checked"))
}

/// The game and the Viewer, installed (the packages' file sizes: about 14.7 GB).
pub const INSTALLED_BYTES: u64 = 14_700_000_000;

/// The room an install from Square Enix takes at its peak (see install's `consume`), with 1 GB over
/// for the update after it.
pub fn needed_bytes(consume: bool) -> u64 {
    let set: u64 = PARTS.iter().map(|p| p.size).sum();
    let largest = PARTS.iter().map(|p| p.size).max().unwrap_or(0);
    INSTALLED_BYTES + if consume { largest } else { set } + 1_000_000_000
}

/// Bytes free where `path` is (the nearest folder of it that exists); None where that cannot be told.
pub fn free_bytes(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let mut at = path;
        while !at.exists() {
            at = at.parent()?;
        }
        let c = std::ffi::CString::new(at.as_os_str().to_string_lossy().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            return None;
        }
        Some(st.f_bavail as u64 * st.f_frsize as u64)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// How far an install into `root` has come, for one that stopped (the app closed, the phone
/// restarted): the volumes downloaded (whole, and the bytes of one under way), and whether the
/// unpacking had begun. Install again picks up from it.
/// Deletes what an install under `root` put there: the root (the game and the PlayOnline Viewer)
/// and the installer set downloaded beside it, whole or in part. Returns the bytes freed.
pub fn remove(root: &Path) -> Result<u64, String> {
    fn size(p: &Path) -> u64 {
        match std::fs::symlink_metadata(p) {
            Ok(m) if m.is_dir() => std::fs::read_dir(p).map(|d| d.flatten().map(|e| size(&e.path())).sum()).unwrap_or(0),
            Ok(m) => m.len(),
            Err(_) => 0,
        }
    }
    let mut freed = 0;
    for dir in [default_download_dir(root), root.to_path_buf()] {
        if !dir.exists() {
            continue;
        }
        freed += size(&dir);
        std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    Ok(freed)
}

#[derive(serde::Serialize, Default)]
pub struct Partial {
    pub downloaded: u64,
    pub unpacking: bool,
}

pub fn partial(root: &Path) -> Partial {
    let dir = default_download_dir(root);
    let mut downloaded = 0;
    for part in PARTS.iter() {
        let path = dir.join(part.name);
        downloaded += path.metadata().map(|m| m.len()).unwrap_or(0);
        downloaded += path.with_extension("download").metadata().map(|m| m.len()).unwrap_or(0);
    }
    Partial { downloaded, unpacking: root.join(MARK).exists() }
}

enum Fetch {
    /// worth another try (the connection dropped): what has come so far stays
    Again(String),
    Fail(String),
}

/// One volume into `path`, carrying on from what an earlier try left when the server takes a range
/// (it does not always: then it starts over).
fn fetch(part: &Part, path: &Path, on: &mut dyn FnMut(u64)) -> Result<(), Fetch> {
    let url = format!("{DOWNLOAD_BASE}{}", part.name);
    let tmp = path.with_extension("download");
    let have = tmp.metadata().map(|m| m.len()).unwrap_or(0).min(part.size);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .build()
        .into();
    let mut req = agent.get(&url);
    if have > 0 {
        req = req.header("Range", &format!("bytes={have}-"));
    }
    let mut r = req.call().map_err(|e| Fetch::Again(format!("{url}: {e}")))?;
    let resumed = r.status().as_u16() == 206
        && r.headers().get("content-range").and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with(&format!("bytes {have}-")));
    let mut got = if resumed { have } else { 0 };
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(&tmp)
        .map_err(|e| Fetch::Fail(format!("{}: {e}", tmp.display())))?;
    let mut body = r.body_mut().as_reader();
    let mut buf = vec![0u8; 1 << 20];
    let mut last = std::time::Instant::now();
    loop {
        let n = body.read(&mut buf).map_err(|e| Fetch::Again(format!("{url}: {e}")))?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n]).map_err(|e| Fetch::Fail(format!("{}: {e}", tmp.display())))?;
        got += n as u64;
        if got > part.size {
            let _ = std::fs::remove_file(&tmp);
            return Err(Fetch::Fail(format!("{url}: bigger than it should be")));
        }
        if last.elapsed() > Duration::from_millis(250) {
            last = std::time::Instant::now();
            on(got);
        }
    }
    drop(f);
    if got != part.size {
        return Err(Fetch::Again(format!("{url}: the connection closed at {got} of {} bytes", part.size)));
    }
    std::fs::rename(&tmp, path).map_err(|e| Fetch::Fail(format!("{}: {e}", path.display())))
}

fn md5_of(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = Md5::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_carries_bytes_in_order() {
        let (tx, rx) = sync_channel(2);
        let t = std::thread::spawn(move || {
            let mut w = PipeWriter { tx, buf: Vec::new() };
            for i in 0..3_000_000u32 {
                w.write_all(&[(i % 251) as u8]).unwrap();
            }
            w.flush().unwrap();
        });
        let mut all = Vec::new();
        PipeReader { rx, cur: Vec::new(), at: 0 }.read_to_end(&mut all).unwrap();
        t.join().unwrap();
        assert_eq!(all.len(), 3_000_000);
        assert!(all.iter().enumerate().all(|(i, &b)| b == (i % 251) as u8));
    }

    /// The whole install from a real set (XI_TEST_RAR: its first volume) into XI_TEST_ROOT. Writes
    /// about 15 GB:
    ///   XI_TEST_RAR=~/Downloads/FFXIFullSetup_US.part1.exe XI_TEST_ROOT=/tmp/PlayOnline cargo test --release real_install -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_install() {
        let first = PathBuf::from(std::env::var("XI_TEST_RAR").expect("XI_TEST_RAR"));
        let root = PathBuf::from(std::env::var("XI_TEST_ROOT").expect("XI_TEST_ROOT"));
        let started = std::time::Instant::now();
        let mut last = String::new();
        let game = install(&first, &root, 1, 4, false, &mut |p| {
            let line = format!("[{}/{}] {} {}", p.step, p.steps, p.label, p.fraction.map_or(String::new(), |f| format!("{:.0}%", f * 100.0)));
            if line != last {
                eprintln!("{line}  {}", p.detail);
                last = line;
            }
        })
        .unwrap();
        println!("installed {} in {:.0} s", game.display(), started.elapsed().as_secs_f64());
        assert!(game.join("FFXiMain.dll").is_file());
    }

    #[test]
    fn removing_takes_the_install_and_the_download_and_nothing_beside_them() {
        let base = std::env::temp_dir().join(format!("gf-remove-{}", std::process::id()));
        let root = base.join("PlayOnline");
        std::fs::create_dir_all(game_dir(&root)).unwrap();
        std::fs::write(game_dir(&root).join("FFXiMain.dll"), [0u8; 100]).unwrap();
        std::fs::create_dir_all(default_download_dir(&root)).unwrap();
        std::fs::write(default_download_dir(&root).join("FFXIFullSetup_US.part1.download"), [0u8; 50]).unwrap();
        std::fs::create_dir_all(base.join("DATs")).unwrap();
        assert_eq!(remove(&root).unwrap(), 150);
        assert!(!root.exists() && !default_download_dir(&root).exists());
        assert!(base.join("DATs").exists(), "the player's own folders stay");
        assert_eq!(remove(&root).unwrap(), 0, "nothing there is fine");
        let _ = std::fs::remove_dir_all(&base);
    }
}
