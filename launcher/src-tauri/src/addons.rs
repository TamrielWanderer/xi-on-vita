//! Addons for host64, from their official registries: Windower 4's (Windower/Lua's `live` branch,
//! whose addons/addons.xml is the catalog Windower's launcher reads) and Ashita v4's (the addons
//! AshitaXI/Ashita-v4beta ships; Ashita has no catalog of its own, so each addon's `addon.name`,
//! `author`, `version` and `desc` say what it is).
//!
//! host64 runs both kinds as Lua (xi-on-anything docs/addon-compat-design.md) from the folder the
//! launcher hands it as --data-dir, the launcher's config folder:
//!
//!   <data>/<kind>/addons/<Name>/<Name>.lua   an addon (kind: ashita or windower)
//!   <data>/<kind>/addons/libs/               the libraries the addons share
//!   <data>/windower/res/                     Windower's resources (Windower/Resources, resources_data)
//!   <data>/ashita/config/                    Ashita's config; only what is missing is added
//!   <data>/addons.cfg                        "Name = on" for the addons that load with the game
//!   <data>/account-addons/<id>.cfg           an account's own addons.cfg (account_cfg)
//!
//! Installed addons are shared; which of them are on is each account's. host64 reads and writes
//! <data>/addons.cfg only (its in-game Config > Addons too), so the account's file is copied there
//! when its game starts (for_launch) and back when it ends (after_game). One game runs at a time.
//!
//! XI on Anything's own addons (kind xi) have no registry; they are installed from a file.
//!
//! The launcher's own list of popular addons, resources/addons.json (MANIFEST), picks addons of
//! the registries to show under Popular, and lists third-party addons players expect: each one
//! addon from its GitHub repository, a source of its own (XIUI, statustimers, Skillchains, …). A
//! third-party source is downloaded only when its addon is installed, or checked for updates
//! while it is.
//!
//! Any other addon comes from a file: a .zip (as GitHub's "Download ZIP" or a release makes it)
//! or a folder dropped on the window (install_file). Each addon in it is a folder with <name>.lua
//! in it; its kind is read from what that file names, as host64 reads it (detect_kind).
//! <data>/addon-origins.json remembers which file each came from.
//!
//! A source is a GitHub repository at a branch, or at its latest release. Its commit comes from
//! git's own ref advertisement (no API quota), and its files from GitHub's tarball of that commit, kept in
//! <data>/addon-cache until a newer commit replaces it. Installing an addon copies its folder and
//! brings the shared libraries up to that commit too; an update copies it again. An addon's data/
//! folder (Windower keeps its settings there) is written only where nothing is yet, as Windower's
//! own launcher does, and Remove keeps it.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;

struct Source {
    id: &'static str,
    kind: &'static str,
    repo: &'static str,
    track: Track,
    /// the folders of the repository that are kept: (in the repository, under <data>/<kind>/)
    take: &'static [(&'static str, &'static str)],
    /// its libraries, resources or config are what every addon of its kind shares
    shared: bool,
}

#[derive(Clone, Copy)]
enum Track {
    Branch(&'static str),
    /// the release GitHub calls latest (not drafts, pre-releases or bare tags)
    LatestRelease,
}

const WINDOWER: Source = Source {
    id: "windower",
    kind: "windower",
    repo: "Windower/Lua",
    track: Track::Branch("live"),
    take: &[("addons/", "addons/")],
    shared: true,
};
const WINDOWER_RES: Source = Source {
    id: "windower-res",
    kind: "windower",
    repo: "Windower/Resources",
    track: Track::Branch("master"),
    take: &[("resources_data/", "res/")],
    shared: true,
};
const ASHITA: Source = Source {
    id: "ashita",
    kind: "ashita",
    repo: "AshitaXI/Ashita-v4beta",
    track: Track::Branch("main"),
    take: &[("addons/", "addons/"), ("config/", "config/")],
    shared: true,
};
const SOURCES: [&Source; 3] = [&ASHITA, &WINDOWER, &WINDOWER_RES];
/// the registries whose addons the catalog lists
const LISTED: [&Source; 2] = [&ASHITA, &WINDOWER];

/// host64's kinds, in the order it picks one when a name is in more than one
const KINDS: [&str; 3] = ["xi", "ashita", "windower"];

fn check_kind(kind: &str) -> Result<(), String> {
    match KINDS.contains(&kind) {
        true => Ok(()),
        false => Err(format!("No addons of kind {kind}.")),
    }
}

// --- the launcher's list of popular addons -----------------------------------------------------

const MANIFEST: &str = include_str!("../../resources/addons.json");

#[derive(Deserialize)]
struct Manifest {
    addons: Vec<Pick>,
}

#[derive(Deserialize)]
struct Pick {
    kind: String,
    name: String,
    /// "owner/name" on GitHub; empty: the registry's addon of this name
    #[serde(default)]
    repo: String,
    /// tracked instead of the latest release
    #[serde(default)]
    branch: String,
    /// the folder in the repository that holds <name>.lua, "" for its root
    #[serde(default)]
    path: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    description: String,
}

/// A pick, and for a third-party one its source.
struct Popular {
    pick: Pick,
    src: Option<Source>,
}

/// The manifest's picks. Their sources live as long as the launcher, as the registries' do.
fn popular() -> &'static [Popular] {
    static LIST: OnceLock<Vec<Popular>> = OnceLock::new();
    LIST.get_or_init(|| {
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let manifest: Manifest = serde_json::from_str(MANIFEST).expect("resources/addons.json");
        manifest
            .addons
            .into_iter()
            .filter(|p| check_kind(&p.kind).is_ok() && plain_name(&p.name))
            .map(|pick| {
                let src = (!pick.repo.is_empty()).then(|| {
                    let from = if pick.path.is_empty() { String::new() } else { format!("{}/", pick.path.trim_matches('/')) };
                    let take: &'static [(&'static str, &'static str)] =
                        Box::leak(vec![(leak(from), leak(format!("addons/{}/", pick.name)))].into_boxed_slice());
                    Source {
                        id: leak(format!("x-{}-{}", pick.kind, pick.name.to_lowercase())),
                        kind: leak(pick.kind.clone()),
                        repo: leak(pick.repo.clone()),
                        track: if pick.branch.is_empty() { Track::LatestRelease } else { Track::Branch(leak(pick.branch.clone())) },
                        take,
                        shared: false,
                    }
                });
                Popular { pick, src }
            })
            .collect()
    })
}

/// A name that is a folder and an addons.cfg key: letters, digits, '-' and '_'.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.len() < 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

const AGENT: &str = concat!("xi-on-mac-launcher/", env!("CARGO_PKG_VERSION"));

pub(crate) fn get(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    ureq::get(url).header("User-Agent", AGENT).call().map_err(|e| format!("{url}: {e}"))
}

/// What a source tracks, as the window says it: "live", "v1.8.4".
fn track_name(src: &Source, at: &str) -> String {
    match src.track {
        Track::Branch(b) => b.to_string(),
        Track::LatestRelease => at.to_string(),
    }
}

/// The commit a source is at now, and its tag for a release.
fn head(src: &Source) -> Result<(String, String), String> {
    let url = format!("https://github.com/{}.git/info/refs?service=git-upload-pack", src.repo);
    let mut r = get(&url)?;
    let text = r.body_mut().with_config().limit(4 << 20).read_to_string().map_err(|e| e.to_string())?;
    match src.track {
        Track::Branch(b) => {
            let sha = commit_in_refs(&text, &format!("refs/heads/{b}")).ok_or_else(|| format!("{} has no branch {b}", src.repo))?;
            Ok((sha, String::new()))
        }
        Track::LatestRelease => {
            let tag = latest_release(src.repo)?;
            // an annotated tag's commit is its peeled line
            let sha = commit_in_refs(&text, &format!("refs/tags/{tag}^{{}}"))
                .or_else(|| commit_in_refs(&text, &format!("refs/tags/{tag}")))
                .ok_or_else(|| format!("{} has no tag {tag}", src.repo))?;
            Ok((sha, tag))
        }
    }
}

/// The tag of the release GitHub calls latest: where /releases/latest redirects (no API quota).
/// A renamed repository redirects to the new name's /releases/latest first, which is followed.
pub(crate) fn latest_release(repo: &str) -> Result<String, String> {
    let mut url = format!("https://github.com/{repo}/releases/latest");
    let agent: ureq::Agent = ureq::Agent::config_builder().max_redirects(0).http_status_as_error(false).build().into();
    for _ in 0..3 {
        let r = agent.get(&url).header("User-Agent", AGENT).call().map_err(|e| format!("{url}: {e}"))?;
        let location = r.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("");
        if let Some((_, tag)) = location.rsplit_once("/releases/tag/") {
            return Some(tag.to_string())
                .filter(|t| !t.is_empty() && !t.contains('/'))
                .ok_or_else(|| format!("{repo} has no release"));
        }
        if !location.starts_with("https://github.com/") || !location.ends_with("/releases/latest") {
            break;
        }
        url = location.to_string();
    }
    Err(format!("{repo} has no release"))
}

/// pkt-lines: "<4 hex length><40 hex commit> <ref>[\0capabilities]"
fn commit_in_refs(text: &str, reference: &str) -> Option<String> {
    let want = format!(" {reference}");
    text.split('\n').find_map(|line| {
        let at = line.find(&want)?;
        let after = line[at + want.len()..].chars().next();
        if !matches!(after, None | Some('\0')) || at < 40 {
            return None;
        }
        let sha = &line[at - 40..at];
        sha.bytes().all(|b| b.is_ascii_hexdigit()).then(|| sha.to_string())
    })
}

/// The files a source takes, under where they go in <data>/<kind>/ ("addons/fps/fps.lua"), with
/// their contents.
type Files = BTreeMap<String, Vec<u8>>;

fn cache_dir(data: &Path) -> PathBuf {
    data.join("addon-cache")
}

/// The cached archive: its commit, its tag (empty for a branch) and where it is. Cache files are
/// "<id>-<commit>.tar.gz", and a release's "<id>-<commit>-<tag>.tar.gz".
fn cached(data: &Path, src: &Source) -> Option<(String, String, PathBuf)> {
    fs::read_dir(cache_dir(data))
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let (sha, tag) = cache_name(&e.file_name().to_string_lossy(), src)?;
            Some((e.metadata().and_then(|m| m.modified()).ok(), sha, tag, e.path()))
        })
        .max_by_key(|(t, _, _, _)| *t)
        .map(|(_, sha, tag, path)| (sha, tag, path))
}

/// A cache file's commit and tag when it is the source's ("windower-<commit>…" is not
/// windower-res's, nor "windower-res-<commit>…" windower's).
fn cache_name(name: &str, src: &Source) -> Option<(String, String)> {
    let rest = name.strip_prefix(src.id)?.strip_prefix('-')?.strip_suffix(".tar.gz")?;
    let (sha, tag) = rest.split_once('-').unwrap_or((rest, ""));
    (sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then(|| (sha.to_string(), tag.to_string()))
}

/// The source's archive at its current commit, downloaded unless the cache has it; older ones go.
fn fetch(data: &Path, src: &Source, progress: &dyn Fn(String)) -> Result<(String, String, PathBuf), String> {
    progress(format!("Checking {}…", src.repo));
    let (sha, tag) = head(src)?;
    if !tag.chars().all(|c| c.is_ascii_alphanumeric() || "._+".contains(c)) {
        return Err(format!("{}: the release tag {tag} is not one the launcher takes", src.repo));
    }
    let dir = cache_dir(data);
    let name = if tag.is_empty() { format!("{}-{sha}.tar.gz", src.id) } else { format!("{}-{sha}-{tag}.tar.gz", src.id) };
    let path = dir.join(name);
    if path.exists() && lacks_submodules(&path, src) {
        let _ = fs::remove_file(&path);
    }
    if !path.exists() {
        let what = if tag.is_empty() { sha[..7].to_string() } else { tag.clone() };
        progress(format!("Downloading {} ({what})…", src.repo));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut r = get(&format!("https://codeload.github.com/{}/tar.gz/{sha}", src.repo))?;
        let part = path.with_extension("part");
        let mut out = fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut body = r.body_mut().with_config().limit(256 << 20).reader();
        std::io::copy(&mut body, &mut out).map_err(|e| format!("{}: {e}", src.repo))?;
        out.flush().map_err(|e| e.to_string())?;
        drop(out);
        read_archive(&part, src).map_err(|e| format!("{}: the download is damaged ({e})", src.repo))?;
        if !src.shared {
            add_submodules(&part, src, &sha, progress).map_err(|e| format!("{}: {e}", src.repo))?;
        }
        fs::rename(&part, &path).map_err(|e| e.to_string())?;
    }
    for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let part = name.strip_suffix(".tar.part").map(|n| format!("{n}.tar.gz")); // a download cut short
        if cache_name(part.as_deref().unwrap_or(&name), src).is_some() && e.path() != path {
            let _ = fs::remove_file(e.path());
        }
    }
    Ok((sha, tag, path))
}

/// A third-party source's cached archive that still has empty folders where its submodules go:
/// one cached before the launcher fetched submodules, or one GitHub's API could not answer for.
fn lacks_submodules(path: &Path, src: &Source) -> bool {
    !src.shared && fs::File::open(path).map_err(|e| e.to_string()).and_then(tar_files).is_ok_and(|(f, d)| !empty_taken(&f, &d, src).is_empty())
}

/// A relative path that stays where it is put.
fn safe(rel: &str) -> bool {
    !rel.is_empty() && Path::new(rel).components().all(|c| matches!(c, Component::Normal(_)))
}

fn read_archive(path: &Path, src: &Source) -> Result<Files, String> {
    let f = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(f));
    let mut files = Files::new();
    for entry in ar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let full = entry.path().map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
        // "<repo>-<commit>/<path>"
        let Some((_, rel)) = full.split_once('/') else { continue };
        let Some((from, to)) = src.take.iter().find(|(from, _)| rel.starts_with(from)) else { continue };
        let local = format!("{to}{}", &rel[from.len()..]);
        if !safe(&local) {
            continue;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        files.insert(local, bytes);
    }
    if files.is_empty() {
        return Err("it has none of the expected folders".into());
    }
    Ok(files)
}

// --- git submodules ----------------------------------------------------------------------------
//
// GitHub's archives, and its Download ZIP, leave a repository's submodules out: each comes as an
// empty folder, and .gitmodules is often left out too (export-ignore). Addons keep shared
// libraries that way (gdifonts in zonename, Balloon, tHotBar and tCrossBar) and fail to load
// without them, so the launcher fetches them too.

/// The submodules a .gitmodules names that are on GitHub: (path, "owner/name").
fn submodules(text: &str) -> Vec<(String, String)> {
    text.split("[submodule")
        .skip(1)
        .filter_map(|section| {
            let value = |key: &str| {
                section.lines().find_map(|l| {
                    let (k, v) = l.split_once('=')?;
                    (k.trim() == key).then(|| v.trim().to_string())
                })
            };
            let path = value("path")?.trim_matches('/').to_string();
            let repo = github_repo(&value("url")?)?;
            safe(&path).then_some((path, repo))
        })
        .collect()
}

/// "owner/name" of a GitHub repository's URL, https or ssh.
fn github_repo(url: &str) -> Option<String> {
    let rest = ["https://github.com/", "http://github.com/", "git@github.com:", "ssh://git@github.com/"]
        .iter()
        .find_map(|p| url.strip_prefix(p))?
        .trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, name) = rest.split_once('/')?;
    let ok = |s: &str| !s.is_empty() && !s.starts_with('.') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    (ok(owner) && ok(name)).then(|| format!("{owner}/{name}"))
}

/// The empty submodule folders that a .gitmodules in `files` names: (the folder in `files`,
/// ending in '/'; the submodule's repository).
fn missing_submodules(files: &Files) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (p, bytes) in files {
        let Some(dir) = p.strip_suffix(".gitmodules").filter(|d| d.is_empty() || d.ends_with('/')) else { continue };
        for (path, repo) in submodules(&String::from_utf8_lossy(bytes)) {
            let folder = format!("{dir}{path}/");
            if !files.keys().any(|k| k.starts_with(&folder)) {
                out.push((folder, repo));
            }
        }
    }
    out
}

/// What `repo` at `commit` has at `path` when it is a submodule on GitHub: its repository and the
/// commit it is pinned to. Archives don't say, so this asks GitHub's API.
fn submodule_at(repo: &str, commit: &str, path: &str) -> Result<Option<(String, String)>, String> {
    let url = format!("https://api.github.com/repos/{repo}/contents/{path}?ref={commit}");
    let mut r = get(&url)?;
    let v: serde_json::Value = serde_json::from_reader(r.body_mut().with_config().limit(1 << 20).reader()).map_err(|e| format!("{url}: {e}"))?;
    if v.get("type").and_then(|t| t.as_str()) != Some("submodule") {
        return Ok(None);
    }
    let sha = v.get("sha").and_then(|s| s.as_str()).unwrap_or("");
    let sub = v.get("submodule_git_url").and_then(|u| u.as_str()).and_then(github_repo);
    let hex = sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit());
    Ok(sub.filter(|_| hex).map(|s| (s, sha.to_string())))
}

/// A tar.gz's files, by their full path in it ("<repo>-<commit>/<path>"), and its folders
/// ("<repo>-<commit>/<path>/").
fn tar_files(r: impl Read) -> Result<(Files, BTreeSet<String>), String> {
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(r));
    let (mut files, mut dirs) = (Files::new(), BTreeSet::new());
    for entry in ar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let full = entry.path().map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
        let full = full.trim_end_matches('/');
        if !safe(full) {
            continue;
        }
        if entry.header().entry_type().is_dir() {
            dirs.insert(format!("{full}/"));
        } else if entry.header().entry_type().is_file() {
            let mut bytes = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            files.insert(full.to_string(), bytes);
        }
    }
    Ok((files, dirs))
}

/// A GitHub repository's files at a commit ("HEAD": its default branch), by their path in it.
fn repo_files(repo: &str, at: &str) -> Result<Files, String> {
    let mut r = get(&format!("https://codeload.github.com/{repo}/tar.gz/{at}"))?;
    let (all, _) = tar_files(r.body_mut().with_config().limit(64 << 20).reader()).map_err(|e| format!("{repo}: {e}"))?;
    let files: Files = all.into_iter().filter_map(|(p, b)| Some((p.split_once('/')?.1.to_string(), b))).collect();
    if files.is_empty() {
        return Err(format!("{repo} has no files"));
    }
    Ok(files)
}

/// The empty folders of a source's archive in what the source takes, where a submodule may be:
/// (the folder in the archive, its path in the repository).
fn empty_taken(files: &Files, dirs: &BTreeSet<String>, src: &Source) -> Vec<(String, String)> {
    dirs.iter()
        .filter(|d| !files.keys().any(|k| k.starts_with(d.as_str())) && !dirs.iter().any(|o| o != *d && o.starts_with(d.as_str())))
        .filter_map(|d| {
            let path = d.split_once('/')?.1;
            src.take.iter().any(|(from, _)| !path.is_empty() && path.starts_with(from)).then(|| (d.clone(), path.trim_end_matches('/').to_string()))
        })
        .collect()
}

/// Adds the submodules of a source's archive to it, each at the commit the source pins it to. The
/// archive is written again without its empty folders, so a cached one that still has them is one
/// from before this, or one GitHub's API could not answer for (it allows 60 calls an hour): the
/// next check tries again.
fn add_submodules(archive: &Path, src: &Source, commit: &str, progress: &dyn Fn(String)) -> Result<(), String> {
    let (mut files, dirs) = tar_files(fs::File::open(archive).map_err(|e| e.to_string())?)?;
    let empty = empty_taken(&files, &dirs, src);
    if empty.is_empty() {
        return Ok(());
    }
    let listed: HashMap<String, String> = missing_submodules(&files).into_iter().collect();
    for (folder, path) in empty {
        let found = match (submodule_at(src.repo, commit, &path), listed.get(&folder)) {
            (Ok(found), _) => found,
            (Err(_), Some(repo)) => Some((repo.clone(), "HEAD".to_string())),
            (Err(e), None) => {
                progress(format!("{}: {path} is left empty for now ({e})", src.repo));
                return Ok(());
            }
        };
        let Some((repo, at)) = found else { continue };
        progress(format!("Downloading {repo}…"));
        files.extend(repo_files(&repo, &at)?.into_iter().map(|(rel, b)| (format!("{folder}{rel}"), b)));
    }
    let tmp = archive.with_extension("subs");
    let gz = flate2::write::GzEncoder::new(fs::File::create(&tmp).map_err(|e| e.to_string())?, flate2::Compression::default());
    let mut out = tar::Builder::new(gz);
    for (p, bytes) in &files {
        let mut h = tar::Header::new_gnu();
        h.set_size(bytes.len() as u64);
        h.set_mode(0o644);
        out.append_data(&mut h, p, bytes.as_slice()).map_err(|e| e.to_string())?;
    }
    out.into_inner().and_then(|gz| gz.finish()).map_err(|e| e.to_string())?;
    fs::rename(&tmp, archive).map_err(|e| e.to_string())
}

/// Fills a dropped file's empty submodule folders that its .gitmodules names (a clone has one), from
/// each submodule's default branch: the file doesn't say which commit they are pinned to.
fn fill_submodules(files: &mut Files, progress: &dyn Fn(String), notes: &mut Vec<String>) {
    for (folder, repo) in missing_submodules(files) {
        progress(format!("Downloading {repo}…"));
        match repo_files(&repo, "HEAD") {
            Ok(sub) => files.extend(sub.into_iter().filter(|(rel, _)| !junk(rel)).map(|(rel, b)| (format!("{folder}{rel}"), b))),
            Err(e) => notes.push(format!("{} is empty in the file, and {repo} could not be downloaded ({e}).", folder.trim_end_matches('/'))),
        }
    }
}

// --- what the window shows ---------------------------------------------------------------------

#[derive(Serialize, Clone)]
pub struct AddonView {
    pub kind: &'static str,
    /// its folder (and the name addons.cfg and the game's commands use)
    pub name: String,
    /// the name the registry gives it, which may differ in case
    pub title: String,
    pub author: String,
    pub version: String,
    pub description: String,
    pub link: String,
    pub installed: bool,
    pub enabled: bool,
    /// installed, and the registry's files differ from it
    pub update: bool,
    /// in a registry or the launcher's list, so Install can fetch it (false: installed from a file
    /// or by hand, or gone from them)
    pub listed: bool,
    /// on the launcher's list of popular addons
    pub popular: bool,
    /// a third-party addon's repository, "owner/name"
    pub repo: String,
    /// the file it was installed from (install_file), else empty
    pub origin: String,
    /// installed, with a settings folder (settings_folder)
    pub settings: bool,
}

#[derive(Serialize, Clone)]
pub struct SourceView {
    pub kind: &'static str,
    pub repo: &'static str,
    /// the branch, or the release's tag
    pub branch: String,
    /// the commit the catalog is from, empty before the first download
    pub commit: String,
    /// Unix seconds of that download
    pub fetched: u64,
}

#[derive(Serialize, Clone, Default)]
pub struct Catalog {
    pub addons: Vec<AddonView>,
    pub sources: Vec<SourceView>,
    /// what went wrong checking for updates, if anything (the cached catalog still shows)
    pub note: String,
}

#[derive(Default, Clone)]
struct Meta {
    title: String,
    author: String,
    version: String,
    description: String,
    link: String,
}

/// Windower's addons.xml: <addon><name>…</name><author>…</author><description>…</description>…
fn windower_catalog(xml: &str) -> HashMap<String, Meta> {
    let field = |block: &str, tag: &str| -> String {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        block
            .find(&open)
            .and_then(|a| block[a + open.len()..].find(&close).map(|b| &block[a + open.len()..a + open.len() + b]))
            .map(|s| xml_text(s.trim()))
            .unwrap_or_default()
    };
    let mut out = HashMap::new();
    for block in xml.split("<addon>").skip(1) {
        let block = block.split("</addon>").next().unwrap_or("");
        let name = field(block, "name");
        if name.is_empty() {
            continue;
        }
        let link = [field(block, "support"), field(block, "bugtracker")].into_iter().find(|l| !l.is_empty()).unwrap_or_default();
        out.insert(
            name.to_lowercase(),
            Meta { title: name, author: field(block, "author"), description: field(block, "description"), link, ..Default::default() },
        );
    }
    out
}

fn xml_text(s: &str) -> String {
    let s = s.strip_prefix("<![CDATA[").and_then(|s| s.strip_suffix("]]>")).unwrap_or(s);
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// An Ashita addon's own fields: `addon.name = 'x';` and the like, at the top of <name>.lua.
fn ashita_meta(lua: &str) -> Meta {
    lua_meta(lua, "addon.")
}

/// A Windower addon's: `_addon.name = 'x'`, for one installed from a file (the registry's come
/// from addons.xml).
fn windower_meta(lua: &str) -> Meta {
    lua_meta(lua, "_addon.")
}

fn lua_meta(lua: &str, prefix: &str) -> Meta {
    let mut m = Meta::default();
    for line in lua.lines().take(200) {
        let line = line.trim();
        let Some(rest) = line.strip_prefix(prefix) else { continue };
        let Some((key, value)) = rest.split_once('=') else { continue };
        let value = value.trim();
        let Some(q) = value.chars().next().filter(|c| *c == '\'' || *c == '"') else { continue };
        let Some(end) = value[1..].find(q) else { continue };
        let text = value[1..1 + end].to_string();
        match key.trim() {
            "name" => m.title = text,
            "author" => m.author = text,
            "version" => m.version = text,
            "desc" => m.description = text,
            "link" => m.link = text,
            _ => {}
        }
    }
    m
}

/// The addons in a source's files: folder name -> its files (relative to addons/<folder>/).
fn addon_folders(files: &Files) -> BTreeMap<String, Vec<(&str, &[u8])>> {
    let mut out: BTreeMap<String, Vec<(&str, &[u8])>> = BTreeMap::new();
    for (path, bytes) in files {
        let Some(rest) = path.strip_prefix("addons/") else { continue };
        let Some((folder, file)) = rest.split_once('/') else { continue };
        if folder == "libs" || folder.starts_with('.') {
            continue;
        }
        out.entry(folder.to_string()).or_default().push((file, bytes));
    }
    // an addon is a folder with <folder>.lua in it
    out.retain(|folder, fs| fs.iter().any(|(f, _)| f.eq_ignore_ascii_case(&format!("{folder}.lua"))));
    out
}

fn kind_root(data: &Path, kind: &str) -> PathBuf {
    data.join(kind)
}

/// The installed addon's folder, matched without regard to case.
fn installed_folder(data: &Path, kind: &str, name: &str) -> Option<PathBuf> {
    let dir = kind_root(data, kind).join("addons");
    fs::read_dir(&dir).ok()?.filter_map(Result::ok).map(|e| e.path()).find(|p| {
        p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)) && p.join(format!("{}.lua", p.file_name().unwrap().to_string_lossy())).exists()
    })
}

fn installed_names(data: &Path, kind: &str) -> Vec<String> {
    let dir = kind_root(data, kind).join("addons");
    let mut out: Vec<String> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "libs" && !n.starts_with('.'))
        .filter(|n| dir.join(n).join(format!("{n}.lua")).exists())
        .collect();
    out.sort();
    out
}

/// A folder in `dir`, matched without regard to case.
fn child_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.filter_map(Result::ok).map(|e| e.path()).find(|p| p.is_dir() && p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)))
}

/// Where an installed addon keeps its settings: Ashita's config/addons/<name>/, else the addon's
/// own data/ folder (Windower's, which holds GearSwap's job files).
fn settings_folder(data: &Path, kind: &str, dir: &Path) -> Option<PathBuf> {
    let name = dir.file_name()?.to_string_lossy();
    let config = match kind {
        "ashita" => child_dir(&kind_root(data, kind).join("config").join("addons"), &name),
        _ => None,
    };
    config.or_else(|| child_dir(dir, "data"))
}

/// Under an addon's data/ folder: its own state, never replaced.
fn is_data(file: &str) -> bool {
    file.split('/').next().is_some_and(|first| first.eq_ignore_ascii_case("data"))
}

/// Whether the installed folder differs from the registry's files (data/ aside).
fn differs(dir: &Path, files: &[(&str, &[u8])]) -> bool {
    files.iter().filter(|(f, _)| !is_data(f)).any(|(f, bytes)| fs::read(dir.join(f)).map_or(true, |b| b != *bytes))
}

// --- addons.cfg ----------------------------------------------------------------------------------

fn cfg_path(data: &Path) -> PathBuf {
    data.join("addons.cfg")
}

/// An account's addons.cfg, made from the shared one the first time (what was on before accounts
/// had their own). No account: the shared one.
fn account_cfg(data: &Path, account: Option<&str>) -> Result<PathBuf, String> {
    let Some(id) = account.filter(|id| !id.is_empty()) else { return Ok(cfg_path(data)) };
    if !safe(id) || id.contains('/') || id.contains('\\') {
        return Err(format!("No account {id}."));
    }
    let path = data.join("account-addons").join(format!("{id}.cfg"));
    if !path.exists() {
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        // with nothing on yet, set_cfg starts the file
        if let Ok(bytes) = fs::read(cfg_path(data)) {
            fs::write(&path, bytes).map_err(|e| e.to_string())?;
        }
    }
    Ok(path)
}

fn copy_cfg(from: &Path, to: &Path) -> Result<(), String> {
    match fs::read(from) {
        Ok(bytes) => {
            let tmp = to.with_extension("cfg.tmp");
            fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
            fs::rename(&tmp, to).map_err(|e| e.to_string())
        }
        Err(_) if to.exists() => fs::remove_file(to).map_err(|e| e.to_string()),
        Err(_) => Ok(()),
    }
}

/// Puts the account's addons.cfg where host64 reads it, before its game starts.
pub fn for_launch(data: &Path, account: &str) -> Result<(), String> {
    let own = account_cfg(data, Some(account))?;
    if own == cfg_path(data) {
        return Ok(());
    }
    copy_cfg(&own, &cfg_path(data))
}

/// Keeps what the game left in addons.cfg (addons turned on or off in it) as the account's.
pub fn after_game(data: &Path, account: &str) -> Result<(), String> {
    let own = account_cfg(data, Some(account))?;
    if own == cfg_path(data) || !cfg_path(data).exists() {
        return Ok(());
    }
    copy_cfg(&cfg_path(data), &own)
}

/// What a phone's app needs to run an account's addons, as host64 there reads them from its own
/// data folder (the same layout as <data>): each enabled addon's folder and its kind's shared
/// libs/, Windower's res/ and Ashita's config/ when an addon of theirs is on, and the account's
/// addons.cfg. Paths are relative to <data>. An addon's data/ folder (its settings) is listed apart:
/// it goes over only where the phone has none yet, as on a desktop install.
pub struct PhoneSet {
    /// folders to copy over what the phone has (code, libraries, resources)
    pub folders: Vec<String>,
    /// settings folders to copy only when the phone lacks them
    pub settings: Vec<String>,
    /// the account's addons.cfg, for <phone data>/addons.cfg
    pub cfg: Vec<u8>,
    /// the enabled addons, for the window
    pub names: Vec<String>,
}

pub fn for_phone(data: &Path, account: Option<&str>) -> Result<PhoneSet, String> {
    let cfg_file = account_cfg(data, account)?;
    let cfg = fs::read(&cfg_file).unwrap_or_default();
    let on: HashMap<String, bool> = read_cfg(&cfg_file);
    let mut set = PhoneSet { folders: Vec::new(), settings: Vec::new(), cfg, names: Vec::new() };
    for kind in KINDS {
        let addons = data.join(kind).join("addons");
        let Ok(entries) = fs::read_dir(&addons) else { continue };
        let mut any = false;
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != "libs" && on.get(&n.to_lowercase()).copied().unwrap_or(false))
            .collect();
        names.sort();
        for name in names {
            let dir = addons.join(&name);
            // everything but data/, which is the addon's settings
            for e in fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten() {
                let item = e.file_name().to_string_lossy().into_owned();
                let rel = format!("{kind}/addons/{name}/{item}");
                if item == "data" && e.path().is_dir() {
                    set.settings.push(rel);
                } else {
                    set.folders.push(rel);
                }
            }
            set.names.push(name);
            any = true;
        }
        if !any {
            continue;
        }
        if addons.join("libs").is_dir() {
            set.folders.push(format!("{kind}/addons/libs"));
        }
        let extra = match kind {
            "windower" => Some("windower/res"),
            "ashita" => Some("ashita/config"),
            _ => None,
        };
        if let Some(x) = extra.filter(|x| data.join(x).is_dir()) {
            set.folders.push(x.to_string());
        }
    }
    Ok(set)
}

/// addons.cfg as host64 reads it (xi-on-anything host/addons/manage.c): "name = on|off|1|0" lines,
/// names without regard to case. Lowercased name -> on.
fn read_cfg(path: &Path) -> HashMap<String, bool> {
    let text = fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_lowercase(), matches!(v.trim().to_lowercase().as_str(), "on" | "1")))
        .collect()
}

fn set_cfg(path: &Path, name: &str, on: bool) -> Result<(), String> {
    let text = fs::read_to_string(path).unwrap_or_else(|_| {
        "# Config > Addons: the addons that load with the game (on) and the ones known but left off.\n".into()
    });
    let value = if on { "on" } else { "off" };
    let mut found = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|l| match l.split_once('=') {
            Some((k, _)) if !l.trim_start().starts_with('#') && k.trim().eq_ignore_ascii_case(name) => {
                found = true;
                format!("{} = {value}", k.trim())
            }
            _ => l.to_string(),
        })
        .collect();
    if !found {
        lines.push(format!("{name} = {value}"));
    }
    let tmp = path.with_extension("cfg.tmp");
    fs::write(&tmp, lines.join("\n") + "\n").map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

// --- the catalog -----------------------------------------------------------------------------

struct Loaded {
    sha: String,
    tag: String,
    fetched: u64,
    files: Files,
}

fn load(data: &Path, src: &Source, refresh: bool, progress: &dyn Fn(String), note: &mut Vec<String>) -> Option<Loaded> {
    // an install reads the cache, so one that lacks its submodules is fetched again first
    let got = if refresh || cached(data, src).is_none_or(|(_, _, path)| lacks_submodules(&path, src)) {
        match fetch(data, src, progress) {
            Ok(x) => Some(x),
            Err(e) => {
                note.push(e);
                cached(data, src)
            }
        }
    } else {
        cached(data, src)
    }?;
    let (sha, tag, path) = got;
    let fetched = fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    match read_archive(&path, src) {
        Ok(files) => Some(Loaded { sha, tag, fetched, files }),
        Err(e) => {
            let _ = fs::remove_file(&path);
            note.push(format!("{}: {e}", src.repo));
            None
        }
    }
}

/// The addons of both registries and the launcher's list, with what is installed and on. `refresh`
/// checks the registries, and the third-party sources of installed addons, for newer commits (and
/// downloads them); otherwise the cached copies are used, and only a registry never downloaded is
/// fetched. A third-party addon not installed shows from the list alone. `enabled` is the
/// account's (account_cfg).
pub fn catalog(data: &Path, account: Option<&str>, refresh: bool, progress: &dyn Fn(String)) -> Catalog {
    let mut notes = Vec::new();
    let cfg = match account_cfg(data, account) {
        Ok(path) => read_cfg(&path),
        Err(e) => {
            notes.push(e);
            HashMap::new()
        }
    };
    let origins = read_origins(data);
    let origin = |kind: &str, name: &str| origins.get(&origin_key(kind, name)).cloned().unwrap_or_default();
    let mut out = Catalog::default();
    let mut seen = Vec::new();
    for src in LISTED {
        let loaded = load(data, src, refresh, progress, &mut notes);
        out.sources.push(SourceView {
            kind: src.kind,
            repo: src.repo,
            branch: track_name(src, loaded.as_ref().map_or("", |l| &l.tag)),
            commit: loaded.as_ref().map(|l| l.sha.clone()).unwrap_or_default(),
            fetched: loaded.as_ref().map_or(0, |l| l.fetched),
        });
        let empty = Files::new();
        let files = loaded.as_ref().map_or(&empty, |l| &l.files);
        let xml = (src.kind == "windower")
            .then(|| files.get("addons/addons.xml").map(|b| windower_catalog(&String::from_utf8_lossy(b))))
            .flatten()
            .unwrap_or_default();
        let folders = addon_folders(files);
        for (folder, its) in &folders {
            // a folder an earlier source lists already
            if seen.contains(&(src.kind, folder.to_lowercase())) {
                continue;
            }
            let meta = if src.kind == "ashita" {
                its.iter()
                    .find(|(f, _)| f.eq_ignore_ascii_case(&format!("{folder}.lua")))
                    .map(|(_, b)| ashita_meta(&String::from_utf8_lossy(b)))
                    .unwrap_or_default()
            } else {
                xml.get(&folder.to_lowercase()).cloned().unwrap_or_default()
            };
            let dir = installed_folder(data, src.kind, folder);
            seen.push((src.kind, folder.to_lowercase()));
            out.addons.push(AddonView {
                kind: src.kind,
                name: folder.clone(),
                title: if meta.title.is_empty() { folder.clone() } else { meta.title },
                author: meta.author,
                version: meta.version,
                description: meta.description,
                link: meta.link,
                installed: dir.is_some(),
                enabled: cfg.get(&folder.to_lowercase()).copied().unwrap_or(false),
                // one installed from a file is not the registry's to update
                update: dir.as_deref().is_some_and(|d| differs(d, its)) && origin(src.kind, folder).is_empty(),
                listed: true,
                popular: false,
                repo: String::new(),
                origin: if dir.is_some() { origin(src.kind, folder) } else { String::new() },
                settings: dir.as_deref().and_then(|d| settings_folder(data, src.kind, d)).is_some(),
            });
        }
    }
    // the launcher's list: registry picks are marked, third-party addons added
    for p in popular() {
        let key = (p.pick.kind.as_str(), p.pick.name.to_lowercase());
        if let Some(x) = out.addons.iter_mut().find(|x| x.kind == key.0 && x.name.to_lowercase() == key.1) {
            x.popular = true;
            if x.description.is_empty() {
                x.description = p.pick.description.clone();
            }
            continue;
        }
        let Some(src) = &p.src else { continue }; // a pick the registry no longer has
        let dir = installed_folder(data, src.kind, &p.pick.name);
        let from_file = dir.is_some() && !origin(src.kind, &p.pick.name).is_empty();
        let loaded = if dir.is_some() && !from_file && (refresh || cached(data, src).is_some()) {
            load(data, src, refresh, progress, &mut notes)
        } else {
            None
        };
        let empty = Files::new();
        let files = loaded.as_ref().map_or(&empty, |l| &l.files);
        let folders = addon_folders(files);
        let its = folders.iter().find(|(f, _)| f.eq_ignore_ascii_case(&p.pick.name)).map(|(_, v)| v);
        let lua = dir.as_ref().and_then(|d| fs::read_to_string(d.join(format!("{}.lua", p.pick.name))).ok());
        let meta = if src.kind == "ashita" { lua.as_deref().map(ashita_meta).unwrap_or_default() } else { Meta::default() };
        seen.push((src.kind, key.1.clone()));
        out.addons.push(AddonView {
            kind: src.kind,
            name: p.pick.name.clone(),
            title: if meta.title.is_empty() { p.pick.name.clone() } else { meta.title },
            author: if p.pick.author.is_empty() { meta.author } else { p.pick.author.clone() },
            version: loaded.as_ref().map(|l| l.tag.trim_start_matches('v').to_string()).filter(|t| !t.is_empty()).unwrap_or(meta.version),
            description: if p.pick.description.is_empty() { meta.description } else { p.pick.description.clone() },
            link: format!("https://github.com/{}", src.repo),
            installed: dir.is_some(),
            enabled: cfg.get(&key.1).copied().unwrap_or(false),
            update: dir.as_deref().zip(its).is_some_and(|(d, its)| differs(d, its)),
            listed: true,
            popular: true,
            repo: src.repo.to_string(),
            origin: if from_file { origin(src.kind, &p.pick.name) } else { String::new() },
            settings: dir.as_deref().and_then(|d| settings_folder(data, src.kind, d)).is_some(),
        });
    }
    // installed from a file or by hand (or dropped from the registry)
    for kind in KINDS {
        for name in installed_names(data, kind) {
            if seen.contains(&(kind, name.to_lowercase())) {
                continue;
            }
            let lua = fs::read_to_string(kind_root(data, kind).join("addons").join(&name).join(format!("{name}.lua"))).unwrap_or_default();
            let meta = match kind {
                "ashita" => ashita_meta(&lua),
                "windower" => windower_meta(&lua),
                _ => Meta::default(),
            };
            out.addons.push(AddonView {
                kind,
                name: name.clone(),
                title: if meta.title.is_empty() { name.clone() } else { meta.title },
                author: meta.author,
                version: meta.version,
                description: meta.description,
                link: meta.link,
                installed: true,
                enabled: cfg.get(&name.to_lowercase()).copied().unwrap_or(false),
                update: false,
                listed: false,
                popular: false,
                repo: String::new(),
                origin: origin(kind, &name),
                settings: settings_folder(data, kind, &kind_root(data, kind).join("addons").join(&name)).is_some(),
            });
        }
    }
    out.addons.sort_by(|a, b| (a.kind, a.title.to_lowercase()).cmp(&(b.kind, b.title.to_lowercase())));
    out.note = notes.join(" ");
    out
}

// --- installing --------------------------------------------------------------------------------

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Brings a kind's shared files up to the cached commit: the libraries, Windower's resources,
/// and what Ashita's config lacks.
fn shared(data: &Path, kind: &str, progress: &dyn Fn(String), notes: &mut Vec<String>) -> Result<(), String> {
    for src in SOURCES.iter().filter(|s| s.kind == kind && s.shared) {
        let Some(l) = load(data, src, false, progress, notes) else {
            return Err(notes.last().cloned().unwrap_or_else(|| format!("{} could not be downloaded.", src.repo)));
        };
        let root = kind_root(data, kind);
        for (rel, bytes) in &l.files {
            let dest = root.join(rel);
            if rel.starts_with("addons/libs/") || rel.starts_with("res/") {
                write_file(&dest, bytes)?;
            } else if rel.starts_with("config/") && !dest.exists() {
                write_file(&dest, bytes)?;
            }
        }
    }
    Ok(())
}

/// Installs an addon (or updates it) from its registry's cached commit, or from its third-party
/// source on the launcher's list, with the shared files, and turns it on for the account when it is
/// new. Either replaces one installed from a file.
pub fn install(data: &Path, account: Option<&str>, kind: &str, name: &str, progress: &dyn Fn(String)) -> Result<(), String> {
    check_kind(kind)?;
    let mut notes = Vec::new();
    // the first source that has it, as the catalog shows it: the registry, then the list
    let third_party = popular().iter().filter_map(|p| p.src.as_ref()).filter(|s| s.kind == kind && s.take[0].1.eq_ignore_ascii_case(&format!("addons/{name}/")));
    let mut found = None;
    for src in LISTED.iter().copied().filter(|s| s.kind == kind).chain(third_party) {
        let Some(l) = load(data, src, false, progress, &mut notes) else { continue };
        if addon_folders(&l.files).keys().any(|f| f.eq_ignore_ascii_case(name)) {
            found = Some(l);
            break;
        }
    }
    let l = found.ok_or_else(|| if notes.is_empty() { format!("{name} is in no registry.") } else { notes.join(" ") })?;
    let folders = addon_folders(&l.files);
    let (folder, files) = folders.iter().find(|(f, _)| f.eq_ignore_ascii_case(name)).expect("found above");
    progress(format!("Installing {folder}…"));
    shared(data, kind, progress, &mut notes)?;
    put(data, account, kind, folder, files)?;
    set_origin(data, kind, folder, None)
}

/// Writes an addon's files into its folder (the installed one's, whatever its case), keeping what
/// its data/ folder has, and turns it on for the account when it is new.
fn put(data: &Path, account: Option<&str>, kind: &str, folder: &str, files: &[(&str, &[u8])]) -> Result<(), String> {
    let was = installed_folder(data, kind, folder);
    let dir = was.clone().unwrap_or_else(|| kind_root(data, kind).join("addons").join(folder));
    for (file, bytes) in files {
        let dest = dir.join(file);
        if is_data(file) && dest.exists() {
            continue;
        }
        write_file(&dest, bytes)?;
    }
    if was.is_none() {
        set_cfg(&account_cfg(data, account)?, folder, true)?; // on for the account that installed it
    }
    Ok(())
}

// --- installing from a file ------------------------------------------------------------------------

fn origins_path(data: &Path) -> PathBuf {
    data.join("addon-origins.json")
}

fn origin_key(kind: &str, name: &str) -> String {
    format!("{kind}/{}", name.to_lowercase())
}

/// "kind/name" -> the file an installed addon came from
fn read_origins(data: &Path) -> HashMap<String, String> {
    fs::read(origins_path(data)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn set_origin(data: &Path, kind: &str, name: &str, file: Option<&str>) -> Result<(), String> {
    let mut all = read_origins(data);
    let key = origin_key(kind, name);
    let changed = match file {
        Some(f) => all.insert(key, f.to_string()).as_deref() != Some(f),
        None => all.remove(&key).is_some(),
    };
    if !changed {
        return Ok(());
    }
    let sorted: BTreeMap<_, _> = all.into_iter().collect();
    let tmp = origins_path(data).with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(&sorted).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    fs::rename(&tmp, origins_path(data)).map_err(|e| e.to_string())
}

/// What a dropped file held: the addons installed ("ashita/XIUI"), and what is worth saying.
#[derive(Serialize, Clone, Default)]
pub struct FileInstall {
    pub installed: Vec<String>,
    pub note: String,
}

const MAX_FILE_BYTES: u64 = 512 << 20;
const MAX_FILES: usize = 50_000;

/// Files that are the system's, not the addon's: Finder's and zip tools' leftovers.
fn junk(rel: &str) -> bool {
    rel.split('/').any(|c| c == "__MACOSX" || c == ".DS_Store" || c == ".git" || c.starts_with("._"))
}

/// A .zip's files, by their path in it ("XIUI-main/XIUI/XIUI.lua").
fn read_zip(path: &Path) -> Result<Files, String> {
    let f = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(f).map_err(|e| format!("not a zip file ({e})"))?;
    if zip.len() > MAX_FILES {
        return Err("it has too many files to be an addon".into());
    }
    let (mut files, mut total) = (Files::new(), 0u64);
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        // a name that would leave the folder is skipped, as read_archive does
        let Some(rel) = entry.enclosed_name().map(|p| p.to_string_lossy().replace('\\', "/")) else { continue };
        if junk(&rel) || !safe(&rel) {
            continue;
        }
        total += entry.size();
        if total > MAX_FILE_BYTES {
            return Err("it is too big to be an addon".into());
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        files.insert(rel, bytes);
    }
    Ok(files)
}

/// A folder's files, by their path under it, the folder's own name first ("XIUI/XIUI.lua").
fn read_folder(path: &Path) -> Result<Files, String> {
    let top = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (mut files, mut total) = (Files::new(), 0u64);
    let mut todo = vec![(path.to_path_buf(), top)];
    while let Some((dir, rel)) = todo.pop() {
        for e in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let sub = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let Ok(t) = e.file_type() else { continue };
            if junk(&sub) || t.is_symlink() {
                continue;
            }
            if t.is_dir() {
                todo.push((e.path(), sub));
            } else if t.is_file() {
                total += e.metadata().map_or(0, |m| m.len());
                if total > MAX_FILE_BYTES || files.len() >= MAX_FILES {
                    return Err("it is too big to be an addon".into());
                }
                files.insert(sub, fs::read(e.path()).map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(files)
}

/// The API an addon's file is written for, as host64 reads it (host/addons/core.c detect_kind):
/// the identifiers it names that are not part of a longer one. None: undecided.
fn detect_kind(src: &str) -> Option<&'static str> {
    const WORDS: [(&str, usize); 6] = [("xi.", 0), ("windower.", 2), ("_addon.", 2), ("ashita.", 1), ("AshitaCore", 1), ("addon.", 1)];
    let b = src.as_bytes();
    let mut count = [0u32; 3];
    for i in 0..b.len() {
        if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_' || b[i - 1] == b'.') {
            continue;
        }
        for (word, kind) in WORDS {
            if b[i..].starts_with(word.as_bytes()) {
                count[kind] += 1;
            }
        }
    }
    let [xi, ashita, windower] = count;
    if xi > 0 && ashita == 0 && windower == 0 {
        Some("xi")
    } else if windower > ashita {
        Some("windower")
    } else if ashita > windower {
        Some("ashita")
    } else {
        None
    }
}

/// An addon found in a file: its name, the folder in the file that is it ("" or "a/b/"), its kind.
#[derive(Debug, PartialEq)]
struct Found {
    name: String,
    prefix: String,
    kind: Option<&'static str>,
}

/// The addons in a file's paths: each folder with its addon's main .lua in it, outermost only (an
/// addon's own libs/ are its). The main file is <folder>.lua; or the one .lua there that says what
/// addon it is (`addon.name` or `_addon.name`); or the .lua whose name is a word of the folder's,
/// as GitHub names a repository's download ("ffxi-zonename-main" holds zonename.lua). `stem` names
/// the file's root (the zip's own name, without .zip).
fn find_addons(files: &Files, stem: &str) -> Vec<Found> {
    // folder ("" or "a/b/") -> its .lua files (name, contents)
    let mut dirs: BTreeMap<String, Vec<(&str, &[u8])>> = BTreeMap::new();
    for (path, bytes) in files {
        let (dir, file) = match path.rsplit_once('/') {
            Some((d, f)) => (format!("{d}/"), f),
            None => (String::new(), path.as_str()),
        };
        if file.to_lowercase().ends_with(".lua") {
            dirs.entry(dir).or_default().push((file, bytes));
        }
    }
    let mut out: Vec<Found> = Vec::new();
    for (dir, luas) in &dirs {
        if out.iter().any(|f| dir.starts_with(&f.prefix)) || dir.split('/').any(|c| c.eq_ignore_ascii_case("libs")) {
            continue;
        }
        let base = dir.trim_end_matches('/').rsplit('/').next().filter(|b| !b.is_empty()).unwrap_or(stem);
        let stem_of = |f: &str| f[..f.len() - 4].to_string();
        let named = luas.iter().find(|(f, _)| stem_of(f).eq_ignore_ascii_case(base));
        let says = || {
            let mut it = luas.iter().filter(|(_, b)| {
                let t = String::from_utf8_lossy(&b[..b.len().min(64 << 10)]);
                t.lines().any(|l| {
                    let l = l.trim_start();
                    l.starts_with("addon.name") || l.starts_with("_addon.name")
                })
            });
            match (it.next(), it.next()) {
                (Some(one), None) => Some(one),
                _ => None,
            }
        };
        let worded = || {
            let words: Vec<String> = base.to_lowercase().split(['-', '_', '.', ' ']).map(String::from).collect();
            luas.iter()
                .filter(|(f, _)| {
                    let s = stem_of(f).to_lowercase();
                    words.contains(&s) || base.to_lowercase().starts_with(&format!("{s}-"))
                })
                .max_by_key(|(f, _)| f.len())
        };
        let Some((main, bytes)) = named.or_else(says).or_else(worded) else { continue };
        let name = stem_of(main);
        if !plain_name(&name) {
            continue;
        }
        out.push(Found { name, prefix: dir.clone(), kind: detect_kind(&String::from_utf8_lossy(bytes)) });
    }
    out
}

/// Installs the addons in a .zip or a folder: each one's folder goes to <data>/<kind>/addons/<name>/,
/// its kind read from its main file, or `hint` (the tab the file was dropped on) when that says
/// nothing. An addon already installed is updated (its data/ kept); a new one is on for the account.
/// Ashita's and Windower's shared libraries come from their registries if they are not there yet.
pub fn install_file(data: &Path, account: Option<&str>, path: &Path, hint: &str, progress: &dyn Fn(String)) -> Result<FileInstall, String> {
    let label = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    progress(format!("Reading {label}…"));
    let mut files = if path.is_dir() {
        read_folder(path)
    } else if label.to_lowercase().ends_with(".zip") {
        read_zip(path)
    } else {
        Err("drop a .zip or a folder".into())
    }
    .map_err(|e| format!("{label}: {e}"))?;
    let stem = if path.is_dir() { "" } else { label.strip_suffix(".zip").or(label.strip_suffix(".ZIP")).unwrap_or(&label) };
    let found = find_addons(&files, stem);
    if found.is_empty() {
        return Err(format!("{label} has no addon in it: an addon is a folder with <name>.lua in it."));
    }
    let mut out = FileInstall::default();
    let mut notes = Vec::new();
    fill_submodules(&mut files, progress, &mut notes);
    let mut kinds = BTreeSet::new();
    for f in &found {
        let kind = f.kind.or_else(|| KINDS.into_iter().find(|k| *k == hint)).unwrap_or("ashita");
        progress(format!("Installing {} ({kind})…", f.name));
        let its: Vec<(&str, &[u8])> = files.iter().filter_map(|(p, b)| p.strip_prefix(&f.prefix).map(|rel| (rel, b.as_slice()))).collect();
        put(data, account, kind, &f.name, &its)?;
        set_origin(data, kind, &f.name, Some(&label))?;
        kinds.insert(kind);
        out.installed.push(format!("{kind}/{}", f.name));
    }
    for kind in kinds {
        let libs = kind_root(data, kind).join("addons").join("libs");
        if kind != "xi" && !libs.is_dir() {
            if let Err(e) = shared(data, kind, progress, &mut notes) {
                notes.push(format!("{kind}'s shared libraries could not be fetched ({e}); its addons need them."));
            }
        }
    }
    out.note = notes.join(" ");
    Ok(out)
}

/// Removes an addon's files, keeping its data/ folder (its settings), and turns it off.
pub fn remove(data: &Path, kind: &str, name: &str) -> Result<(), String> {
    check_kind(kind)?;
    let dir = installed_folder(data, kind, name).ok_or_else(|| format!("{name} is not installed."))?;
    for e in fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten() {
        let p = e.path();
        if is_data(&e.file_name().to_string_lossy()) {
            continue;
        }
        let r = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
        r.map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let _ = fs::remove_dir(&dir); // only when nothing was kept
    // off for every account, so installing it again does not turn it on
    let name = dir.file_name().unwrap().to_string_lossy().into_owned();
    let mut cfgs = vec![cfg_path(data)];
    if let Ok(entries) = fs::read_dir(data.join("account-addons")) {
        cfgs.extend(entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "cfg")));
    }
    for path in cfgs {
        set_cfg(&path, &name, false)?;
    }
    set_origin(data, kind, &name, None)
}

/// An installed addon's folder, or its settings folder, for the file manager. Only a folder that
/// is there is found, so the name can't lead anywhere else.
pub fn folder(data: &Path, kind: &str, name: &str, settings: bool) -> Result<PathBuf, String> {
    check_kind(kind)?;
    if !safe(name) || name.contains('/') || name.contains('\\') {
        return Err(format!("No addon {name}."));
    }
    let dir = installed_folder(data, kind, name).ok_or_else(|| format!("{name} is not installed."))?;
    match settings {
        false => Ok(dir),
        true => settings_folder(data, kind, &dir).ok_or_else(|| format!("{name} has no settings folder yet.")),
    }
}

/// Whether an addon loads with the account's game.
pub fn enable(data: &Path, account: Option<&str>, name: &str, on: bool) -> Result<(), String> {
    if !safe(name) || name.contains('/') {
        return Err(format!("No addon {name}."));
    }
    set_cfg(&account_cfg(data, account)?, name, on)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs() {
        let text = "001e# service=git-upload-pack\n0000\
            0155aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa HEAD\0multi_ack side-band-64k\n\
            003fbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb refs/heads/dev\n\
            0040cccccccccccccccccccccccccccccccccccccccc refs/heads/live\n\
            0044dddddddddddddddddddddddddddddddddddddddd refs/heads/live-old\n0000";
        assert_eq!(commit_in_refs(text, "refs/heads/live").as_deref(), Some("cccccccccccccccccccccccccccccccccccccccc"));
        assert_eq!(commit_in_refs(text, "refs/heads/dev").as_deref(), Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
        assert_eq!(commit_in_refs(text, "refs/heads/main"), None);
        let tags = "003feeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee refs/tags/v1.8.4\n\
            0042ffffffffffffffffffffffffffffffffffffffff refs/tags/v1.8.4^{}\n";
        assert_eq!(commit_in_refs(tags, "refs/tags/v1.8.4^{}").as_deref(), Some("ffffffffffffffffffffffffffffffffffffffff"));
        assert_eq!(commit_in_refs(tags, "refs/tags/v1.8.4").as_deref(), Some("eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"));
    }

    #[test]
    fn windower_xml() {
        let xml = "<addons><addon><name>AnsweringMachine</name><author>Byrth</author>\
            <description>Stores tells &amp; more.</description><bugtracker>https://x/issues</bugtracker>\
            <support>https://discord.gg/x</support></addon><addon><name>autoenterkey</name></addon></addons>";
        let c = windower_catalog(xml);
        let m = &c["answeringmachine"];
        assert_eq!((m.title.as_str(), m.author.as_str(), m.description.as_str()), ("AnsweringMachine", "Byrth", "Stores tells & more."));
        assert_eq!(m.link, "https://discord.gg/x");
        assert!(c.contains_key("autoenterkey"));
    }

    #[test]
    fn ashita_fields() {
        let m = ashita_meta("require('common');\naddon.name    = 'fps';\naddon.author  = \"atom0s\";\naddon.version = '1.1';\naddon.desc    = 'Shows the fps; and more.';\n");
        assert_eq!((m.title.as_str(), m.author.as_str(), m.version.as_str()), ("fps", "atom0s", "1.1"));
        assert_eq!(m.description, "Shows the fps; and more.");
    }

    #[test]
    fn manifest_reads() {
        let list = popular();
        assert!(list.len() > 40);
        let xiui = list.iter().find(|p| p.pick.name == "XIUI").unwrap();
        let src = xiui.src.as_ref().unwrap();
        assert_eq!((src.id, src.kind, src.repo, src.take[0]), ("x-ashita-xiui", "ashita", "tirem/XIUI", ("XIUI/", "addons/XIUI/")));
        let sc = list.iter().find(|p| p.pick.name == "Skillchains").unwrap().src.as_ref().unwrap();
        assert!(matches!(sc.track, Track::Branch("master")) && sc.take[0] == ("", "addons/Skillchains/"));
        assert!(list.iter().any(|p| p.pick.name == "GearSwap" && p.src.is_none()));
        // one entry per addon
        let mut keys: Vec<_> = list.iter().map(|p| (p.pick.kind.as_str(), p.pick.name.to_lowercase())).collect();
        keys.sort();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }

    #[test]
    fn cache_names_are_each_sources() {
        let sha = "a".repeat(40);
        assert_eq!(cache_name(&format!("windower-{sha}.tar.gz"), &WINDOWER), Some((sha.clone(), String::new())));
        assert_eq!(cache_name(&format!("windower-res-{sha}.tar.gz"), &WINDOWER), None);
        assert_eq!(cache_name(&format!("windower-{sha}.tar.gz"), &WINDOWER_RES), None);
        let xiui = popular().iter().find(|p| p.pick.name == "XIUI").unwrap().src.as_ref().unwrap();
        assert_eq!(cache_name(&format!("x-ashita-xiui-{sha}-v1.8.4.tar.gz"), xiui), Some((sha, "v1.8.4".into())));
    }

    #[test]
    fn kinds_from_code() {
        assert_eq!(detect_kind("addon.name = 'fps';\nashita.events.register('d3d_present', ...)"), Some("ashita"));
        assert_eq!(detect_kind("_addon.name = 'Treasury'\nwindower.register_event('load', f)"), Some("windower"));
        assert_eq!(detect_kind("xi.events.on('load', function() end)"), Some("xi"));
        assert_eq!(detect_kind("print('hi')"), None);
    }

    #[test]
    fn addons_in_files() {
        let mut f = Files::new();
        let mut add = |p: &str, t: &str| {
            f.insert(p.to_string(), t.as_bytes().to_vec());
        };
        // GitHub's Download ZIP of a repository whose folder is the addon
        add("XIUI-main/README.md", "");
        add("XIUI-main/XIUI/XIUI.lua", "addon.name = 'XIUI'");
        add("XIUI-main/XIUI/libs/x/x.lua", "");
        // a repository whose root is the addon
        add("ffxi-zonename-main/zonename.lua", "addon.name = 'zonename'");
        add("ffxi-zonename-main/regions.lua", "");
        // one whose main file is the only one saying what it is
        add("Treasury-1.0/main.lua", "_addon.name = 'Treasury'");
        add("Treasury-1.0/helpers.lua", "");
        // a folder of nothing
        add("docs/readme.lua.txt", "");
        let found = find_addons(&f, "x");
        let got: Vec<_> = found.iter().map(|x| (x.name.as_str(), x.prefix.as_str(), x.kind)).collect();
        assert_eq!(
            got,
            vec![
                ("main", "Treasury-1.0/", Some("windower")),
                ("XIUI", "XIUI-main/XIUI/", Some("ashita")),
                ("zonename", "ffxi-zonename-main/", Some("ashita")),
            ]
        );
        // loose files at the zip's root take the zip's name
        let mut g = Files::new();
        g.insert("hush.lua".into(), b"addon.name = 'hush'".to_vec());
        g.insert("lib.lua".into(), b"".to_vec());
        assert_eq!(find_addons(&g, "hush-1.5.2")[0].name, "hush");
    }

    #[test]
    fn install_from_a_folder() {
        let dir = std::env::temp_dir().join(format!("addons-file-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let data = dir.join("data");
        let drop = dir.join("mything");
        fs::create_dir_all(drop.join("data")).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(drop.join("mything.lua"), "xi.events.on('load', function() end)").unwrap();
        fs::write(drop.join("data/settings.lua"), "new").unwrap();
        // the shared libraries are there already, so nothing is downloaded
        for k in ["ashita", "windower"] {
            fs::create_dir_all(data.join(k).join("addons/libs")).unwrap();
        }
        let say = |_: String| {};
        let r = install_file(&data, Some("a"), &drop, "ashita", &say).unwrap();
        assert_eq!(r.installed, vec!["xi/mything"]);
        assert!(data.join("xi/addons/mything/mything.lua").exists());
        assert_eq!(read_cfg(&account_cfg(&data, Some("a")).unwrap()).get("mything"), Some(&true));
        let c = catalog(&data, Some("a"), false, &say);
        let x = c.addons.iter().find(|x| x.name == "mything").unwrap();
        assert!(x.installed && x.enabled && x.kind == "xi" && x.origin == "mything" && !x.listed);
        // again: settings stay
        fs::write(data.join("xi/addons/mything/data/settings.lua"), "mine").unwrap();
        install_file(&data, Some("a"), &drop, "ashita", &say).unwrap();
        assert_eq!(fs::read_to_string(data.join("xi/addons/mything/data/settings.lua")).unwrap(), "mine");
        remove(&data, "xi", "mything").unwrap();
        assert!(read_origins(&data).is_empty());
        assert!(install_file(&data, None, &dir.join("nope.txt"), "ashita", &say).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn paths_stay_put() {
        assert!(safe("addons/fps/fps.lua"));
        assert!(!safe("addons/../../etc/passwd"));
        assert!(!safe("/etc/passwd"));
        assert!(!safe(""));
        assert!(is_data("data/settings.xml") && is_data("Data/x") && !is_data("database.lua"));
    }

    #[test]
    fn folders_and_cfg() {
        let mut files = Files::new();
        files.insert("addons/fps/fps.lua".into(), b"x".to_vec());
        files.insert("addons/fps/data/settings.xml".into(), b"s".to_vec());
        files.insert("addons/libs/common.lua".into(), b"l".to_vec());
        files.insert("addons/notes/readme.md".into(), b"r".to_vec());
        let f = addon_folders(&files);
        assert_eq!(f.keys().collect::<Vec<_>>(), vec!["fps"]);

        let dir = std::env::temp_dir().join(format!("addons-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("windower/addons/fps")).unwrap();
        fs::write(dir.join("windower/addons/fps/fps.lua"), b"x").unwrap();
        assert!(!differs(&dir.join("windower/addons/fps"), &f["fps"]));
        fs::write(dir.join("windower/addons/fps/fps.lua"), b"y").unwrap();
        assert!(differs(&dir.join("windower/addons/fps"), &f["fps"]));
        assert_eq!(installed_names(&dir, "windower"), vec!["fps"]);

        let cfg = cfg_path(&dir);
        set_cfg(&cfg, "FPS", true).unwrap();
        set_cfg(&cfg, "distance", false).unwrap();
        set_cfg(&cfg, "fps", false).unwrap();
        let text = fs::read_to_string(&cfg).unwrap();
        assert!(text.starts_with('#'));
        assert!(text.contains("FPS = off") && text.contains("distance = off") && !text.contains("fps = "));
        assert_eq!(read_cfg(&cfg).get("fps"), Some(&false));
        enable(&dir, Some("a"), "fps", true).unwrap();
        assert_eq!(folder(&dir, "windower", "FPS", false).unwrap(), dir.join("windower/addons/fps"));
        assert!(folder(&dir, "windower", "fps", true).is_err());
        fs::create_dir_all(dir.join("windower/addons/fps/Data")).unwrap();
        assert_eq!(folder(&dir, "windower", "fps", true).unwrap(), dir.join("windower/addons/fps/Data"));
        for (kind, name) in [("windower", ".."), ("windower", "../windower/addons/fps"), ("windower", "nope"), ("pol", "fps")] {
            assert!(folder(&dir, kind, name, false).is_err(), "{kind}/{name}");
        }
        fs::remove_dir(dir.join("windower/addons/fps/Data")).unwrap();
        // Ashita's settings are under config/addons/, in their own case
        fs::create_dir_all(dir.join("ashita/addons/XIUI/data")).unwrap();
        fs::write(dir.join("ashita/addons/XIUI/XIUI.lua"), b"x").unwrap();
        assert_eq!(folder(&dir, "ashita", "xiui", true).unwrap(), dir.join("ashita/addons/XIUI/data"));
        fs::create_dir_all(dir.join("ashita/config/addons/xiui/Milet_1")).unwrap();
        assert_eq!(folder(&dir, "ashita", "XIUI", true).unwrap(), dir.join("ashita/config/addons/xiui"));
        remove(&dir, "windower", "fps").unwrap();
        assert!(!dir.join("windower/addons/fps").exists());
        assert_eq!(read_cfg(&account_cfg(&dir, Some("a")).unwrap()).get("fps"), Some(&false));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_account_has_its_own_addons_on() {
        let dir = std::env::temp_dir().join(format!("addons-accounts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        set_cfg(&cfg_path(&dir), "fps", true).unwrap(); // on before accounts had their own

        // each account starts from the shared file, then goes its own way
        enable(&dir, Some("a"), "distance", true).unwrap();
        enable(&dir, Some("b"), "fps", false).unwrap();
        let on = |id| read_cfg(&account_cfg(&dir, Some(id)).unwrap());
        assert_eq!(on("a").get("fps"), Some(&true));
        assert_eq!(on("a").get("distance"), Some(&true));
        assert_eq!(on("b").get("fps"), Some(&false));
        assert_eq!(on("b").get("distance"), None);

        // the game gets the account's, and what it changes stays the account's
        for_launch(&dir, "b").unwrap();
        assert_eq!(read_cfg(&cfg_path(&dir)).get("fps"), Some(&false));
        set_cfg(&cfg_path(&dir), "timers", true).unwrap(); // turned on in the game
        after_game(&dir, "b").unwrap();
        assert_eq!(on("b").get("timers"), Some(&true));
        for_launch(&dir, "a").unwrap();
        assert_eq!(read_cfg(&cfg_path(&dir)).get("timers"), None);
        assert_eq!(read_cfg(&cfg_path(&dir)).get("distance"), Some(&true));

        assert!(enable(&dir, Some("../x"), "fps", true).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn submodules_read() {
        let text = "[submodule \"gdifonts\"]\n\tpath = gdifonts\n\turl = git@github.com:onimitch/gdifonts.git\n\
            [submodule \"x\"]\n\tpath = libs/x/\n\turl = https://github.com/thornyffxi/x\n\
            [submodule \"y\"]\n\tpath = y\n\turl = https://gitlab.com/a/y.git\n\
            [submodule \"z\"]\n\tpath = ../z\n\turl = https://github.com/a/z\n";
        assert_eq!(
            submodules(text),
            vec![("gdifonts".into(), "onimitch/gdifonts".into()), ("libs/x".into(), "thornyffxi/x".into())]
        );
        assert_eq!(github_repo("ssh://git@github.com/a/b.git/").as_deref(), Some("a/b"));
        assert_eq!(github_repo("https://github.com/a/.."), None);
    }

    #[test]
    fn empty_submodules_found() {
        // a clone dropped on the window: its .gitmodules names the empty folder
        let mut f = Files::new();
        f.insert("ffxi-zonename/.gitmodules".into(), b"[submodule \"g\"]\n path = gdifonts\n url = https://github.com/o/gdifonts\n".to_vec());
        f.insert("ffxi-zonename/zonename.lua".into(), b"".to_vec());
        assert_eq!(missing_submodules(&f), vec![("ffxi-zonename/gdifonts/".into(), "o/gdifonts".into())]);
        f.insert("ffxi-zonename/gdifonts/include.lua".into(), b"".to_vec());
        assert!(missing_submodules(&f).is_empty());
        // a source's archive: the empty folder alone, and only where the source takes files
        let mut f = Files::new();
        f.insert("ffxi-zonename-2.3/zonename.lua".into(), b"".to_vec());
        f.insert("ffxi-zonename-2.3/docs/a.md".into(), b"".to_vec());
        let dirs: BTreeSet<String> = ["ffxi-zonename-2.3/", "ffxi-zonename-2.3/docs/", "ffxi-zonename-2.3/gdifonts/", "ffxi-zonename-2.3/x/", "ffxi-zonename-2.3/x/y/"]
            .into_iter()
            .map(String::from)
            .collect();
        let zonename = popular().iter().find(|p| p.pick.name == "zonename").unwrap().src.as_ref().unwrap();
        assert_eq!(
            empty_taken(&f, &dirs, zonename),
            vec![("ffxi-zonename-2.3/gdifonts/".into(), "gdifonts".into()), ("ffxi-zonename-2.3/x/y/".into(), "x/y".into())]
        );
        let thotbar = popular().iter().find(|p| p.pick.name == "tHotBar").unwrap().src.as_ref().unwrap();
        assert!(empty_taken(&f, &dirs, thotbar).is_empty());
    }

    #[test]
    fn stale_archive_found() {
        let zonename = popular().iter().find(|p| p.pick.name == "zonename").unwrap().src.as_ref().unwrap();
        let path = std::env::temp_dir().join(format!("addons-stale-{}.tar.gz", std::process::id()));
        let write = |entries: &[(&str, bool)]| {
            let gz = flate2::write::GzEncoder::new(fs::File::create(&path).unwrap(), flate2::Compression::default());
            let mut out = tar::Builder::new(gz);
            for (p, dir) in entries {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(if *dir { tar::EntryType::Directory } else { tar::EntryType::Regular });
                h.set_size(0);
                h.set_mode(0o644);
                out.append_data(&mut h, p, &[][..]).unwrap();
            }
            out.into_inner().unwrap().finish().unwrap();
        };
        // as GitHub's archive has it: gdifonts an empty folder
        write(&[("z/", true), ("z/zonename.lua", false), ("z/gdifonts/", true)]);
        assert!(lacks_submodules(&path, zonename));
        write(&[("z/zonename.lua", false), ("z/gdifonts/include.lua", false)]);
        assert!(!lacks_submodules(&path, zonename));
        fs::remove_file(&path).unwrap();
    }

    /// Installs zonename over a cache from before the launcher fetched submodules: GitHub's archive
    /// as it was downloaded then, gdifonts empty.
    ///   cargo test -- --ignored stale_cache_from_github --nocapture
    #[test]
    #[ignore = "downloads from GitHub"]
    fn stale_cache_from_github() {
        let dir = std::env::temp_dir().join(format!("addons-stalenet-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(cache_dir(&dir)).unwrap();
        let src = popular().iter().find(|p| p.pick.name == "zonename").unwrap().src.as_ref().unwrap();
        let (sha, tag) = head(src).unwrap();
        let path = cache_dir(&dir).join(format!("{}-{sha}-{tag}.tar.gz", src.id));
        let mut r = get(&format!("https://codeload.github.com/{}/tar.gz/{sha}", src.repo)).unwrap();
        std::io::copy(&mut r.body_mut().as_reader(), &mut fs::File::create(&path).unwrap()).unwrap();
        assert!(lacks_submodules(&path, src));
        let say = |t: String| println!("{t}");
        install(&dir, None, "ashita", "zonename", &say).unwrap();
        assert!(dir.join("ashita/addons/zonename/gdifonts/include.lua").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Installs zonename, whose gdifonts is a submodule, from the list and from a folder as git
    /// clones it (gdifonts empty, .gitmodules there).
    ///   cargo test -- --ignored submodules_from_github --nocapture
    #[test]
    #[ignore = "downloads from GitHub"]
    fn submodules_from_github() {
        let dir = std::env::temp_dir().join(format!("addons-sub-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let say = |t: String| println!("{t}");
        install(&dir, None, "ashita", "zonename", &say).unwrap();
        assert!(dir.join("ashita/addons/zonename/gdifonts/include.lua").exists());
        let clone = dir.join("ffxi-zonename");
        fs::create_dir_all(clone.join("gdifonts")).unwrap();
        fs::copy(dir.join("ashita/addons/zonename/zonename.lua"), clone.join("zonename.lua")).unwrap();
        fs::write(clone.join(".gitmodules"), "[submodule \"gdifonts\"]\n\tpath = gdifonts\n\turl = git@github.com:onimitch/gdifonts.git\n").unwrap();
        remove(&dir, "ashita", "zonename").unwrap();
        let _ = fs::remove_dir_all(dir.join("ashita/addons/zonename"));
        let got = install_file(&dir, None, &clone, "ashita", &say).unwrap();
        assert_eq!(got.installed, vec!["ashita/zonename"]);
        assert!(got.note.is_empty(), "{}", got.note);
        assert!(dir.join("ashita/addons/zonename/gdifonts/include.lua").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Downloads both registries into a temporary folder and installs one addon of each kind.
    ///   cargo test -- --ignored addons_from_github --nocapture
    #[test]
    #[ignore = "downloads from GitHub"]
    fn addons_from_github() {
        let dir = std::env::temp_dir().join(format!("addons-net-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let say = |t: String| println!("{t}");
        let c = catalog(&dir, None, true, &say);
        assert!(c.note.is_empty(), "{}", c.note);
        for s in &c.sources {
            println!("{} {}@{} {}", s.kind, s.repo, s.branch, &s.commit[..7]);
        }
        let count = |k: &str| c.addons.iter().filter(|a| a.kind == k).count();
        println!("ashita {} windower {}", count("ashita"), count("windower"));
        assert!(count("ashita") > 50 && count("windower") > 100);
        let fps = c.addons.iter().find(|a| a.kind == "ashita" && a.name == "fps").unwrap();
        println!("fps: {} by {} v{}: {}", fps.title, fps.author, fps.version, fps.description);
        let am = c.addons.iter().find(|a| a.kind == "windower" && a.name.eq_ignore_ascii_case("answeringmachine")).unwrap();
        println!("{}: by {}: {}", am.title, am.author, am.description);

        let xiui = c.addons.iter().find(|a| a.kind == "ashita" && a.name == "XIUI").expect("XIUI is listed");
        assert!(xiui.popular && xiui.listed && !xiui.installed && xiui.repo == "tirem/XIUI");
        let gs = c.addons.iter().find(|a| a.kind == "windower" && a.name == "GearSwap").unwrap();
        assert!(gs.popular && gs.repo.is_empty());
        install(&dir, None, "ashita", "XIUI", &say).unwrap();
        assert!(dir.join("ashita/addons/XIUI/XIUI.lua").exists());
        assert!(dir.join("ashita/addons/XIUI/libs").is_dir());
        // every third-party addon on the list is where the list says
        for p in popular().iter().filter(|p| p.src.is_some()) {
            install(&dir, None, &p.pick.kind, &p.pick.name, &say).unwrap_or_else(|e| panic!("{}: {e}", p.pick.name));
            assert!(installed_folder(&dir, &p.pick.kind, &p.pick.name).is_some(), "{}", p.pick.name);
        }
        let c = catalog(&dir, None, false, &say);
        let xiui = c.addons.iter().find(|a| a.kind == "ashita" && a.name == "XIUI").unwrap();
        println!("XIUI: v{} by {}: {}", xiui.version, xiui.author, xiui.description);
        assert!(xiui.installed && xiui.enabled && !xiui.update);
        // GitHub's Download ZIP of a repository, as a player would drop it
        let zip = dir.join("ashita-hush-main.zip");
        let mut r = get("https://codeload.github.com/clanofartisans/ashita-hush/zip/refs/heads/main").unwrap();
        fs::write(&zip, r.body_mut().with_config().limit(16 << 20).read_to_vec().unwrap()).unwrap();
        remove(&dir, "ashita", "hush").unwrap();
        let got = install_file(&dir, None, &zip, "windower", &say).unwrap();
        assert_eq!(got.installed, vec!["ashita/hush"]);
        let c = catalog(&dir, None, false, &say);
        let hush = c.addons.iter().find(|a| a.name == "hush").unwrap();
        assert!(hush.installed && hush.enabled && hush.origin == "ashita-hush-main.zip" && !hush.update);
        install(&dir, None, "ashita", "fps", &say).unwrap();
        install(&dir, None, "windower", &am.name, &say).unwrap();
        assert!(dir.join("ashita/addons/fps/fps.lua").exists());
        assert!(dir.join("ashita/addons/libs").is_dir());
        assert!(dir.join("ashita/config").is_dir());
        assert!(dir.join(format!("windower/addons/{0}/{0}.lua", am.name)).exists());
        assert!(dir.join("windower/addons/libs").is_dir());
        assert!(dir.join("windower/res/items.lua").exists());
        let c = catalog(&dir, None, false, &say);
        let fps = c.addons.iter().find(|a| a.kind == "ashita" && a.name == "fps").unwrap();
        assert!(fps.installed && fps.enabled && !fps.update);
        println!("addons.cfg:\n{}", fs::read_to_string(dir.join("addons.cfg")).unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }
}
