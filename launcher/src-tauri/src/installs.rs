//! The game's copies beyond Square Enix's own install (gamefiles): a private server's client from a
//! mirror, or one copied from a folder the player picks on the phone (an SD card, a USB drive, the
//! phone's storage: Android's folder picker, FolderCopy.kt). Each goes in a folder of its own under
//! installs_dir() and is never updated from PlayOnline: a private server's client stays the build
//! it is.
//!
//! A mirror is a URL of
//! - an archive of a game folder: .zip, read from the server a piece at a time where it answers
//!   ranges (nothing is downloaded twice, and a dropped connection only costs the piece), else as a
//!   stream; or .tar, .tar.gz;
//! - or a folder of one served as a listing (Apache's and nginx's index pages and the like),
//!   fetched a file at a time.
//!
//! Trying again carries on: a file already whole in the install is not fetched again (an archive's
//! stream is still read through).

use crate::installer::Progress;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Set to stop the install under way (installs_cancel); each install clears it when it starts.
pub static CANCEL: AtomicBool = AtomicBool::new(false);

const CANCELLED: &str = "Stopped.";

/// Where installs other than Square Enix's go: beside its install root (PlayOnline).
pub fn installs_dir() -> PathBuf {
    let root = crate::gamefiles::default_root();
    root.parent().unwrap_or(&root).join("Installs")
}

/// An install's own folder, by its id (letters, digits and dashes only: it is a folder name).
pub fn dir_of(id: &str) -> Result<PathBuf, String> {
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(format!("Not an install's id: {id}"));
    }
    Ok(installs_dir().join(id))
}

/// The folder in `dir` holding FFXiMain.dll: `dir` itself, or one a few folders down (an archive's
/// "FINAL FANTASY XI", or "PlayOnline/SquareEnix/FINAL FANTASY XI").
pub fn locate(dir: &Path) -> Option<PathBuf> {
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..5 {
        let mut next = vec![];
        for d in level {
            if d.join("FFXiMain.dll").is_file() {
                return Some(d);
            }
            if let Ok(rd) = std::fs::read_dir(&d) {
                let mut subs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
                subs.sort();
                next.extend(subs);
            }
        }
        level = next;
    }
    None
}

/// Deletes an install the launcher made: Square Enix's ("squareenix": the game, the PlayOnline
/// Viewer and any of the installer downloaded), or one under installs_dir(). Returns the bytes freed.
pub fn remove(id: &str) -> Result<u64, String> {
    if id == "squareenix" {
        return crate::gamefiles::remove(&crate::gamefiles::default_root());
    }
    let dir = dir_of(id)?;
    let freed = size(&dir);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    for extra in [status_path(id), cancel_path(id)] {
        let _ = std::fs::remove_file(extra);
    }
    Ok(freed)
}

pub fn size(p: &Path) -> u64 {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::read_dir(p).map(|d| d.flatten().map(|e| size(&e.path())).sum()).unwrap_or(0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// Where FolderCopy.kt says how a copy from a picked folder is going (JSON), and the file whose being
/// there asks it to stop.
pub fn status_path(id: &str) -> PathBuf {
    installs_dir().join(format!("{id}.status.json"))
}
pub fn cancel_path(id: &str) -> PathBuf {
    installs_dir().join(format!("{id}.cancel"))
}

// --- from a mirror ---------------------------------------------------------------------------------

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into()
}

enum Kind {
    Zip,
    Tar,
    Listing,
}

/// What the URL is, from its name, else from what the server says it is.
fn kind_of(url: &str, content_type: &str) -> Option<Kind> {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    let ct = content_type.to_ascii_lowercase();
    if path.ends_with(".zip") || ct.contains("zip") && !ct.contains("gzip") {
        Some(Kind::Zip)
    } else if [".tar", ".tar.gz", ".tgz"].iter().any(|e| path.ends_with(e)) || ct.contains("x-tar") || ct.contains("gzip") {
        Some(Kind::Tar)
    } else if ct.contains("text/html") || path.ends_with('/') {
        Some(Kind::Listing)
    } else {
        None
    }
}

/// Installs the game from `url` into `dest` (an install's own folder); returns the folder holding
/// FFXiMain.dll.
pub fn from_url(url: &str, dest: &Path, report: &mut dyn FnMut(Progress)) -> Result<PathBuf, String> {
    CANCEL.store(false, Ordering::SeqCst);
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("The address starts with https:// (or http://).".into());
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    report(Progress { step: 1, steps: 2, label: "Connecting".into(), fraction: None, detail: url.into() });
    let agent = agent();
    let r = agent.get(url).call().map_err(|e| format!("{url}: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("{url}: the server answered {}", r.status()));
    }
    let ct = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let len = r.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    let ranges = r.headers().get("accept-ranges").and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("bytes"));
    let kind = kind_of(url, &ct).ok_or_else(|| {
        format!("{url} is not a .zip, .tar or .tar.gz of the game's folder, or a listing of its files (the server says it is {}).", if ct.is_empty() { "nothing in particular" } else { &ct })
    })?;
    match kind {
        Kind::Zip => match (ranges, len) {
            (true, Some(len)) => {
                drop(r);
                zip_ranged(&agent, url, len, dest, report)?
            }
            _ => zip_stream(r.into_body().into_reader(), len, dest, report)?,
        },
        Kind::Tar => tar_stream(r.into_body().into_reader(), len, dest, report)?,
        Kind::Listing => {
            let page = r.into_body().read_to_string().map_err(|e| format!("{url}: {e}"))?;
            listing(&agent, url, page, dest, report)?
        }
    }
    locate(dest).ok_or_else(|| "That has no FFXiMain.dll in it: it is not a FINAL FANTASY XI folder.".into())
}

/// `rel` (an archive's or listing's path) as a path under `dest`, or None when it would leave it.
fn inside(dest: &Path, rel: &Path) -> Option<PathBuf> {
    let mut out = dest.to_path_buf();
    let mut any = false;
    for c in rel.components() {
        match c {
            Component::Normal(n) => {
                out.push(n);
                any = true;
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    any.then_some(out)
}

/// Writes `from` into `path` through a .part file, so a file there is always a whole one.
fn write_file(path: &Path, from: &mut dyn Read, on: &mut dyn FnMut(u64)) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("{}part", path.extension().map(|e| format!("{}.", e.to_string_lossy())).unwrap_or_default()));
    let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if CANCEL.load(Ordering::SeqCst) {
            drop(f);
            let _ = std::fs::remove_file(&tmp);
            return Err(CANCELLED.into());
        }
        let n = from.read(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n]).map_err(|e| format!("{}: {e}", tmp.display()))?;
        on(n as u64);
    }
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

fn whole(path: &Path, size: u64) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.len() == size)
}

/// A file on a server that answers ranges, read as if it were here: a piece of a few MB at a time,
/// each tried again when the connection drops.
struct Ranged<'a> {
    agent: &'a ureq::Agent,
    url: &'a str,
    len: u64,
    pos: u64,
    buf: Vec<u8>,
    buf_at: u64,
}

impl Ranged<'_> {
    const PIECE: u64 = 4 << 20;
    fn fill(&mut self) -> io::Result<()> {
        let end = (self.pos + Self::PIECE).min(self.len) - 1;
        let mut last = String::new();
        for attempt in 0..6 {
            if CANCEL.load(Ordering::SeqCst) {
                return Err(io::Error::other(CANCELLED));
            }
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(2 * attempt));
            }
            let r = self.agent.get(self.url).header("Range", &format!("bytes={}-{end}", self.pos)).call();
            match r {
                Ok(mut r) if r.status().as_u16() == 206 => {
                    let mut buf = Vec::with_capacity((end + 1 - self.pos) as usize);
                    match r.body_mut().as_reader().read_to_end(&mut buf) {
                        Ok(_) if buf.len() as u64 == end + 1 - self.pos => {
                            self.buf = buf;
                            self.buf_at = self.pos;
                            return Ok(());
                        }
                        Ok(_) => last = "the piece came short".into(),
                        Err(e) => last = e.to_string(),
                    }
                }
                Ok(r) => last = format!("the server answered {} to a range", r.status()),
                Err(e) => last = e.to_string(),
            }
        }
        Err(io::Error::other(format!("{}: {last}", self.url)))
    }
}

impl Read for Ranged<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len {
            return Ok(0);
        }
        if self.pos < self.buf_at || self.pos >= self.buf_at + self.buf.len() as u64 {
            self.fill()?;
        }
        let at = (self.pos - self.buf_at) as usize;
        let n = out.len().min(self.buf.len() - at);
        out[..n].copy_from_slice(&self.buf[at..at + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Ranged<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::End(d) => self.len as i64 + d,
            SeekFrom::Current(d) => self.pos as i64 + d,
        };
        if pos < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "before the start"));
        }
        self.pos = pos as u64;
        Ok(self.pos)
    }
}

fn zip_ranged(agent: &ureq::Agent, url: &str, len: u64, dest: &Path, report: &mut dyn FnMut(Progress)) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(Ranged { agent, url, len, pos: 0, buf: vec![], buf_at: 0 }).map_err(|e| format!("{url}: {e}"))?;
    let total: u64 = (0..zip.len()).filter_map(|i| zip.by_index_raw(i).ok().map(|f| f.size())).sum();
    let mut done = 0u64;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| format!("{url}: {e}"))?;
        let Some(rel) = f.enclosed_name() else { continue };
        let Some(path) = inside(dest, &rel) else { continue };
        if f.is_dir() {
            let _ = std::fs::create_dir_all(&path);
            continue;
        }
        let size = f.size();
        let name = rel.to_string_lossy().into_owned();
        if !whole(&path, size) {
            let mut shown = 0u64;
            write_file(&path, &mut f, &mut |n| {
                shown += n;
                if shown >= 8 << 20 {
                    done += shown;
                    shown = 0;
                    report(progress("Downloading and unpacking", done, Some(total), &name));
                }
            })?;
            done += shown;
        } else {
            done += size;
        }
        report(progress("Downloading and unpacking", done, Some(total), &name));
    }
    Ok(())
}

/// Counts what goes through it, for an archive read as a stream.
struct Counted<R> {
    inner: R,
    n: std::rc::Rc<std::cell::Cell<u64>>,
}
impl<R: Read> Read for Counted<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if CANCEL.load(Ordering::SeqCst) {
            return Err(io::Error::other(CANCELLED));
        }
        let n = self.inner.read(out)?;
        self.n.set(self.n.get() + n as u64);
        Ok(n)
    }
}

fn zip_stream(r: impl Read, len: Option<u64>, dest: &Path, report: &mut dyn FnMut(Progress)) -> Result<(), String> {
    let read = std::rc::Rc::new(std::cell::Cell::new(0));
    let mut r = io::BufReader::with_capacity(1 << 20, Counted { inner: r, n: read.clone() });
    loop {
        let entry = zip::read::read_zipfile_from_stream(&mut r).map_err(|e| {
            if CANCEL.load(Ordering::SeqCst) { CANCELLED.to_string() } else { format!("The zip could not be read as it came: {e}. A server that answers ranges reads any zip.") }
        })?;
        let Some(mut f) = entry else { break };
        let Some(rel) = f.enclosed_name() else { continue };
        let Some(path) = inside(dest, &rel) else { continue };
        if f.is_dir() {
            let _ = std::fs::create_dir_all(&path);
            continue;
        }
        let name = rel.to_string_lossy().into_owned();
        if whole(&path, f.size()) {
            io::copy(&mut f, &mut io::sink()).map_err(|e| e.to_string())?;
        } else {
            write_file(&path, &mut f, &mut |_| {})?;
        }
        report(progress("Downloading and unpacking", read.get(), len, &name));
    }
    Ok(())
}

fn tar_stream(r: impl Read, len: Option<u64>, dest: &Path, report: &mut dyn FnMut(Progress)) -> Result<(), String> {
    let read = std::rc::Rc::new(std::cell::Cell::new(0));
    let mut r = io::BufReader::with_capacity(1 << 20, Counted { inner: r, n: read.clone() });
    let gz = io::BufRead::fill_buf(&mut r).map_err(|e| e.to_string())?.starts_with(&[0x1f, 0x8b]);
    let r: Box<dyn Read> = if gz { Box::new(flate2::read::GzDecoder::new(r)) } else { Box::new(r) };
    let mut tar = tar::Archive::new(r);
    let entries = tar.entries().map_err(|e| e.to_string())?;
    for entry in entries {
        let mut e = entry.map_err(|e| if CANCEL.load(Ordering::SeqCst) { CANCELLED.to_string() } else { e.to_string() })?;
        let Ok(rel) = e.path().map(|p| p.into_owned()) else { continue };
        let Some(path) = inside(dest, &rel) else { continue };
        match e.header().entry_type() {
            tar::EntryType::Directory => {
                let _ = std::fs::create_dir_all(&path);
            }
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                let size = e.header().size().unwrap_or(u64::MAX);
                if !whole(&path, size) {
                    write_file(&path, &mut e, &mut |_| {})?;
                }
                report(progress("Downloading and unpacking", read.get(), len, &rel.to_string_lossy()));
            }
            _ => {} // links and the like: a game folder has none
        }
    }
    Ok(())
}

fn progress(label: &str, done: u64, total: Option<u64>, name: &str) -> Progress {
    let f = total.filter(|t| *t > 0).map(|t| (done as f64 / t as f64).min(1.0) as f32);
    let detail = match total {
        Some(t) => format!("{:.1} of {:.1} GB · {name}", done as f64 / 1e9, t as f64 / 1e9),
        None => format!("{:.1} GB · {name}", done as f64 / 1e9),
    };
    Progress { step: 2, steps: 2, label: label.into(), fraction: f, detail }
}

// --- a folder served as a listing ------------------------------------------------------------------

/// The links in an index page.
fn hrefs(page: &str) -> Vec<String> {
    let mut out = vec![];
    let lower = page.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find("href=") {
        let start = at + i + 5;
        let rest = &page[start..];
        let (q, body) = match rest.chars().next() {
            Some(c @ ('"' | '\'')) => (Some(c), &rest[1..]),
            _ => (None, rest),
        };
        let end = match q {
            Some(c) => body.find(c),
            None => body.find(|c: char| c.is_whitespace() || c == '>'),
        }
        .unwrap_or(body.len());
        out.push(body[..end].replace("&amp;", "&"));
        at = start + 1;
    }
    out
}

fn origin(url: &str) -> &str {
    let after = url.find("://").map(|i| i + 3).unwrap_or(0);
    match url[after..].find('/') {
        Some(i) => &url[..after + i],
        None => url,
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A link on the page at `dir` (ending in /) as a full URL under `base`, or None for one that goes
/// elsewhere: up, to another site, a sorting link.
fn resolve(base: &str, dir: &str, href: &str) -> Option<String> {
    if href.is_empty() || href.starts_with(['?', '#']) || href.starts_with("mailto:") || href.starts_with("javascript:") {
        return None;
    }
    let href = href.split(['?', '#']).next()?;
    let full = if href.contains("://") {
        href.to_string()
    } else if href.starts_with('/') {
        format!("{}{href}", origin(dir))
    } else {
        format!("{dir}{href}")
    };
    if full.len() <= base.len() || !full.starts_with(base) {
        return None;
    }
    let rel = &full[base.len()..];
    if rel.split('/').any(|c| c == ".." || c == ".") {
        return None;
    }
    Some(full)
}

/// Every file under a listing: (its URL, its path in the folder).
fn crawl(agent: &ureq::Agent, base: &str, first: String, report: &mut dyn FnMut(Progress)) -> Result<Vec<(String, PathBuf)>, String> {
    let mut files = vec![];
    let mut dirs = vec![(base.to_string(), Some(first))];
    let mut seen = std::collections::HashSet::new();
    while let Some((dir, page)) = dirs.pop() {
        if CANCEL.load(Ordering::SeqCst) {
            return Err(CANCELLED.into());
        }
        let page = match page {
            Some(p) => p,
            None => agent.get(&dir).call().and_then(|r| r.into_body().read_to_string()).map_err(|e| format!("{dir}: {e}"))?,
        };
        for href in hrefs(&page) {
            let Some(url) = resolve(base, &dir, &href) else { continue };
            if !seen.insert(url.clone()) {
                continue;
            }
            if url.ends_with('/') {
                dirs.push((url, None));
            } else {
                let rel = PathBuf::from(percent_decode(&url[base.len()..]));
                files.push((url, rel));
                if files.len() > 300_000 {
                    return Err("That listing has more files than a game folder holds.".into());
                }
            }
        }
        report(Progress { step: 1, steps: 2, label: "Listing the files".into(), fraction: None, detail: format!("{} files so far", files.len()) });
    }
    Ok(files)
}

fn listing(agent: &ureq::Agent, url: &str, page: String, dest: &Path, report: &mut dyn FnMut(Progress)) -> Result<(), String> {
    let base = if url.ends_with('/') { url.to_string() } else { format!("{url}/") };
    let files = crawl(agent, &base, page, report)?;
    if files.is_empty() {
        return Err(format!("{url} lists no files."));
    }
    if !files.iter().any(|(_, rel)| rel.file_name().is_some_and(|n| n.eq_ignore_ascii_case("FFXiMain.dll"))) {
        return Err(format!("{url} lists no FFXiMain.dll: it is not a FINAL FANTASY XI folder."));
    }
    let n = files.len();
    let mut bytes = 0u64;
    for (i, (file_url, rel)) in files.iter().enumerate() {
        let Some(path) = inside(dest, rel) else { continue };
        if path.is_file() {
            continue; // whole: write_file only ever leaves whole files
        }
        let mut last = String::new();
        let mut ok = false;
        for attempt in 0..5 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(2 * attempt));
            }
            match agent.get(file_url).call() {
                Ok(r) if r.status().is_success() => {
                    let mut body = r.into_body().into_reader();
                    match write_file(&path, &mut body, &mut |n| bytes += n) {
                        Ok(()) => {
                            ok = true;
                            break;
                        }
                        Err(e) if e == CANCELLED => return Err(e),
                        Err(e) => last = e,
                    }
                }
                Ok(r) => last = format!("the server answered {}", r.status()),
                Err(e) => last = e.to_string(),
            }
        }
        if !ok {
            return Err(format!("{file_url}: {last}"));
        }
        report(Progress {
            step: 2,
            steps: 2,
            label: "Downloading".into(),
            fraction: Some((i + 1) as f32 / n as f32),
            detail: format!("{} of {n} files · {:.1} GB · {}", i + 1, bytes as f64 / 1e9, rel.to_string_lossy()),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_archives_paths_stay_inside_the_install() {
        let d = Path::new("/x/inst");
        assert_eq!(inside(d, Path::new("FINAL FANTASY XI/FFXiMain.dll")), Some(d.join("FINAL FANTASY XI/FFXiMain.dll")));
        assert_eq!(inside(d, Path::new("./a/b")), Some(d.join("a/b")));
        assert_eq!(inside(d, Path::new("../evil")), None);
        assert_eq!(inside(d, Path::new("/etc/passwd")), None);
        assert_eq!(inside(d, Path::new("")), None);
    }

    #[test]
    fn a_listings_links_are_its_files_and_folders_only() {
        let page = r#"<a href="?C=N;O=D">Name</a> <a href="../">Parent</a> <a href="FFXiMain.dll">FFXiMain.dll</a>
            <a href='ROM/'>ROM/</a> <a href="/other/x">x</a> <a href="/srv/ffxi/ROM2/">ROM2</a>
            <a href="https://elsewhere.example/a">a</a> <a href=FFXi.dll>FFXi.dll</a> <a href="My%20Files/a.txt">a</a>"#;
        let base = "https://m.example/srv/ffxi/";
        let got: Vec<_> = hrefs(page).iter().filter_map(|h| resolve(base, base, h)).collect();
        assert_eq!(
            got,
            [
                "https://m.example/srv/ffxi/FFXiMain.dll",
                "https://m.example/srv/ffxi/ROM/",
                "https://m.example/srv/ffxi/ROM2/",
                "https://m.example/srv/ffxi/FFXi.dll",
                "https://m.example/srv/ffxi/My%20Files/a.txt",
            ]
        );
        assert_eq!(percent_decode("My%20Files/a.txt"), "My Files/a.txt");
    }

    #[test]
    fn what_a_url_is() {
        assert!(matches!(kind_of("https://a/b/client.zip", ""), Some(Kind::Zip)));
        assert!(matches!(kind_of("https://a/b/dl?id=3", "application/zip"), Some(Kind::Zip)));
        assert!(matches!(kind_of("https://a/b/c.tar.gz", "application/gzip"), Some(Kind::Tar)));
        assert!(matches!(kind_of("https://a/ffxi/", "text/html; charset=utf-8"), Some(Kind::Listing)));
        assert!(kind_of("https://a/b/setup.exe", "application/octet-stream").is_none());
    }

    #[test]
    fn the_game_is_found_a_few_folders_down() {
        let d = std::env::temp_dir().join(format!("inst-locate-{}", std::process::id()));
        let game = d.join("PlayOnline/SquareEnix/FINAL FANTASY XI");
        std::fs::create_dir_all(&game).unwrap();
        assert_eq!(locate(&d), None);
        std::fs::write(game.join("FFXiMain.dll"), b"").unwrap();
        assert_eq!(locate(&d), Some(game));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_zip_read_as_a_stream_unpacks_and_a_second_pass_keeps_whole_files() {
        let d = std::env::temp_dir().join(format!("inst-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut buf = io::Cursor::new(vec![]);
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            w.add_directory("FINAL FANTASY XI/", o).unwrap();
            w.start_file("FINAL FANTASY XI/FFXiMain.dll", o).unwrap();
            w.write_all(&[7u8; 5000]).unwrap();
            w.start_file("../escape.txt", o).unwrap();
            w.write_all(b"no").unwrap();
            w.finish().unwrap();
        }
        let bytes = buf.into_inner();
        zip_stream(io::Cursor::new(bytes.clone()), Some(bytes.len() as u64), &d, &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(d.join("FINAL FANTASY XI/FFXiMain.dll")).unwrap(), vec![7u8; 5000]);
        assert!(!d.parent().unwrap().join("escape.txt").exists());
        zip_stream(io::Cursor::new(bytes), None, &d, &mut |_| {}).unwrap();
        assert_eq!(locate(&d), Some(d.join("FINAL FANTASY XI")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
