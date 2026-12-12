//! What a Windows Installer package (.msi) puts where, read from its tables: the game's and the
//! PlayOnline Viewer's packages are plain file copies (WiX), so installing them is unpacking their
//! cabinets with each file sent to its folder. Nothing in them is run; their registry values are
//! the launcher's own (resources/ffxi.reg).
//!
//! Folders are under INSTALLDIR, the "PlayOnline" folder in Program Files on Windows: the game goes
//! to INSTALLDIR/SquareEnix/FINAL FANTASY XI and the Viewer beside it. Files outside INSTALLDIR
//! (shortcuts) are left out.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

const ROOT_DIR: &str = "INSTALLDIR";

/// Where one of the package's files goes, how big it is, and its MD5 when the package has one
/// (MsiFileHash: unversioned files).
#[derive(Clone, Debug)]
pub struct Target {
    pub path: PathBuf,
    pub size: u64,
    pub md5: Option<[u8; 16]>,
}

pub struct Package {
    /// by the File table's key, which is each file's name in the cabinets
    pub files: HashMap<String, Target>,
    /// the Media table's cabinets in order: a file beside the package, or "#name", a stream in it
    pub cabinets: Vec<String>,
}

impl Package {
    pub fn bytes(&self) -> u64 {
        self.files.values().map(|t| t.size).sum()
    }
}

/// The name a DefaultDir value gives its folder: "target:source" names the target, "short|long"
/// is the long name, "." is the parent itself.
fn dir_name(default_dir: &str) -> Option<String> {
    let target = default_dir.split(':').next().unwrap_or(default_dir);
    let long = target.rsplit('|').next().unwrap_or(target);
    (long != "." && !long.is_empty()).then(|| long.to_string())
}

/// A path the package names, made safe to join under the root: one plain folder or file name.
fn safe_part(name: &str) -> Result<&str, String> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(format!("the package names an unsafe path ({name:?})"));
    }
    Ok(name)
}

/// Reads the package at `msi`, with INSTALLDIR at `root`.
pub fn read(msi: &Path, root: &Path) -> Result<Package, String> {
    let show = |e: std::io::Error| format!("{}: {e}", msi.display());
    let mut p = msi::open(msi).map_err(show)?;
    let rows = |p: &mut msi::Package<std::fs::File>, t: &str| -> Result<Vec<msi::Row>, String> {
        Ok(p.select_rows(msi::Select::table(t)).map_err(|e| format!("{}: {t}: {e}", msi.display()))?.collect())
    };
    let text = |v: &msi::Value| v.as_str().map(str::to_string);

    let mut dirs: HashMap<String, (Option<String>, String)> = HashMap::new();
    for r in rows(&mut p, "Directory")? {
        let id = text(&r["Directory"]).ok_or("a folder without a name")?;
        dirs.insert(id, (text(&r["Directory_Parent"]), text(&r["DefaultDir"]).unwrap_or_default()));
    }
    let mut paths: HashMap<String, Option<PathBuf>> = HashMap::new();
    fn resolve(
        id: &str,
        dirs: &HashMap<String, (Option<String>, String)>,
        root: &Path,
        paths: &mut HashMap<String, Option<PathBuf>>,
        depth: usize,
    ) -> Result<Option<PathBuf>, String> {
        if id == ROOT_DIR {
            return Ok(Some(root.to_path_buf()));
        }
        if let Some(p) = paths.get(id) {
            return Ok(p.clone());
        }
        if depth > 64 {
            return Err("the package's folders go round in a circle".into());
        }
        let p = match dirs.get(id) {
            Some((Some(parent), default)) if parent != id => match resolve(parent, dirs, root, paths, depth + 1)? {
                Some(base) => Some(match dir_name(default) {
                    Some(name) => base.join(safe_part(&name)?),
                    None => base,
                }),
                None => None,
            },
            _ => None, // TARGETDIR, or a folder of the system's: not under INSTALLDIR
        };
        paths.insert(id.to_string(), p.clone());
        Ok(p)
    }

    let mut component_dir: HashMap<String, String> = HashMap::new();
    for r in rows(&mut p, "Component")? {
        if let (Some(c), Some(d)) = (text(&r["Component"]), text(&r["Directory_"])) {
            component_dir.insert(c, d);
        }
    }
    let mut hashes: HashMap<String, [u8; 16]> = HashMap::new();
    if p.has_table("MsiFileHash") {
        for r in rows(&mut p, "MsiFileHash")? {
            let Some(key) = text(&r["File_"]) else { continue };
            let mut md5 = [0u8; 16];
            for (i, col) in ["HashPart1", "HashPart2", "HashPart3", "HashPart4"].iter().enumerate() {
                let part = r[*col].as_int().unwrap_or(0);
                md5[i * 4..i * 4 + 4].copy_from_slice(&part.to_le_bytes());
            }
            // empty files are listed with a hash of zeros
            if md5 != [0; 16] {
                hashes.insert(key, md5);
            }
        }
    }

    let mut files = HashMap::new();
    for r in rows(&mut p, "File")? {
        let key = text(&r["File"]).ok_or("a file without a key")?;
        let component = text(&r["Component_"]).unwrap_or_default();
        let Some(dir) = component_dir.get(&component) else { continue };
        let Some(base) = resolve(dir, &dirs, root, &mut paths, 0)? else { continue };
        let name = text(&r["FileName"]).unwrap_or_default();
        let name = name.rsplit('|').next().unwrap_or(&name).to_string();
        let size = r["FileSize"].as_int().unwrap_or(0).max(0) as u64;
        let md5 = hashes.get(&key).copied();
        files.insert(key, Target { path: base.join(safe_part(&name)?), size, md5 });
    }

    let mut media: Vec<(i32, String)> = Vec::new();
    for r in rows(&mut p, "Media")? {
        if let Some(cab) = text(&r["Cabinet"]).filter(|c| !c.is_empty()) {
            media.push((r["LastSequence"].as_int().unwrap_or(0), cab));
        }
    }
    media.sort();
    Ok(Package { files, cabinets: media.into_iter().map(|(_, c)| c).collect() })
}

/// Reads a stream inside the package (an embedded cabinet, "#name" in the Media table) with `f`.
pub fn with_stream<T>(msi: &Path, name: &str, f: impl FnOnce(&mut dyn std::io::Read) -> Result<T, String>) -> Result<T, String> {
    let mut p = msi::open(msi).map_err(|e| format!("{}: {e}", msi.display()))?;
    let mut s = p.read_stream(name).map_err(|e| format!("{}: {name}: {e}", msi.display()))?;
    f(&mut s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_dir_names() {
        assert_eq!(dir_name("retdx9ia|FINAL FANTASY XI").as_deref(), Some("FINAL FANTASY XI"));
        assert_eq!(dir_name(".:Programs"), None);
        assert_eq!(dir_name("mov").as_deref(), Some("mov"));
        assert_eq!(dir_name("PFiles:Program Files").as_deref(), Some("PFiles"));
        assert!(safe_part("..").is_err());
        assert!(safe_part("a/b").is_err());
    }
}
