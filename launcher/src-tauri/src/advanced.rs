//! The client's own Config > Advanced settings, in the files the client keeps them in, so the
//! launcher and the game's menu edit the same values:
//!
//! - fx.txt in the client's cache folder (runtime/portable/cachedir.h): the renderer's settings,
//!   `key=value` lines. The client reads it at start and again whenever it changes, so a change
//!   here reaches a running game too. A key left out is the client's default.
//! - modern.cfg in the data folder (host64 --data-dir, the launcher's config folder): frame rate,
//!   interface shape, nameplates, high res glyphs, hidden menu items, addon scale, the Command
//!   key, the music and sound effects volumes. Read when the game starts, the volumes again
//!   whenever it changes; the game writes it again when its menu changes one.
//!
//! Both are edited in place: a key's line is rewritten or taken out and every other line is kept.
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// The client's cache folder, as cachedir.h finds it: FFXI_CACHE_DIR, else the platform's.
pub fn cache_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("FFXI_CACHE_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").filter(|d| !d.is_empty()).map(|d| PathBuf::from(d).join("FFXI"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").filter(|d| !d.is_empty()).map(|h| PathBuf::from(h).join("Library/Caches/FFXI"))
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(x) = std::env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()) {
            return Some(PathBuf::from(x).join("FFXI"));
        }
        std::env::var_os("HOME").filter(|d| !d.is_empty()).map(|h| PathBuf::from(h).join(".cache/FFXI"))
    }
}

/// fx.txt: FFXI_FX_FILE, else the cache folder's.
pub fn fx_file() -> Option<PathBuf> {
    if let Some(f) = std::env::var_os("FFXI_FX_FILE").filter(|f| !f.is_empty()) {
        return Some(PathBuf::from(f));
    }
    cache_dir().map(|d| d.join("fx.txt"))
}

pub fn modern_file(config_dir: &Path) -> PathBuf {
    config_dir.join("modern.cfg")
}

/// A key=value file's values (spaces round the `=` allowed, as fx.txt's reader takes them).
pub fn read_kv(path: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in fs::read_to_string(path).unwrap_or_default().lines() {
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            if !k.is_empty() && !k.starts_with('#') {
                out.insert(k.to_string(), v.trim().to_string());
            }
        }
    }
    out
}

/// key's line set to value (or taken out with None); the file's other lines kept as they are.
pub fn write_kv(path: &Path, key: &str, value: Option<&str>) -> Result<(), String> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = Vec::new();
    let mut done = false;
    for line in text.lines() {
        let is_key = line.split_once('=').map(|(k, _)| k.trim() == key).unwrap_or(false);
        if !is_key {
            lines.push(line.to_string());
        } else if let (Some(v), false) = (value, done) {
            lines.push(format!("{key}={v}"));
            done = true;
        }
    }
    if let (Some(v), false) = (value, done) {
        lines.push(format!("{key}={v}"));
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, out).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[derive(Serialize)]
pub struct Advanced {
    pub fx: HashMap<String, String>,
    pub modern: HashMap<String, String>,
    pub fx_file: String,
    pub modern_file: String,
}

pub fn read(config_dir: &Path) -> Advanced {
    let fx = fx_file();
    let modern = modern_file(config_dir);
    Advanced {
        fx: fx.as_deref().map(read_kv).unwrap_or_default(),
        modern: read_kv(&modern),
        fx_file: fx.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        modern_file: modern.to_string_lossy().into_owned(),
    }
}

/// One setting: file "fx" or "modern", the key, and its value (None: back to the client's default).
pub fn set(config_dir: &Path, file: &str, key: &str, value: Option<&str>) -> Result<(), String> {
    if key.is_empty() || !key.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') {
        return Err(format!("not a setting: {key}"));
    }
    if value.is_some_and(|v| v.contains(['\n', '\r', '='])) {
        return Err("not a value".into());
    }
    match file {
        "fx" => write_kv(&fx_file().ok_or("no cache folder for fx.txt")?, key, value),
        "modern" => write_kv(&modern_file(config_dir), key, value),
        _ => Err(format!("not a settings file: {file}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_in_place() {
        let dir = std::env::temp_dir().join(format!("xi-adv-{}", std::process::id()));
        let f = dir.join("fx.txt");
        let _ = fs::remove_dir_all(&dir);
        write_kv(&f, "aa", Some("1")).unwrap();
        fs::write(&f, "# note\naa=1\nsharpen = 0.3\n").unwrap();
        write_kv(&f, "sharpen", Some("0.5")).unwrap();
        write_kv(&f, "water", Some("0")).unwrap();
        write_kv(&f, "aa", None).unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "# note\nsharpen=0.5\nwater=0\n");
        let kv = read_kv(&f);
        assert_eq!(kv.get("sharpen").map(String::as_str), Some("0.5"));
        assert!(!kv.contains_key("aa"));
        let _ = fs::remove_dir_all(&dir);
    }
}
