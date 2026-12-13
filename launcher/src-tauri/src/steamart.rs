//! Steam's artwork for the launcher's own shortcut (Linux, the Steam Deck): the launcher added to
//! Steam as a non-Steam game gets the portrait and wide tiles, the banner, the logo over it and the
//! icon in resources/steam, the first time each version of the launcher runs (installed, or updated).
//!
//! Steam keeps its shortcuts in userdata/<user>/config/shortcuts.vdf (binary VDF), and their art in
//! userdata/<user>/config/grid, named by the shortcut's app id:
//!
//!   <appid>p.png       600x900   the portrait tile (library)
//!   <appid>.png        920x430   the wide tile (recent games)
//!   <appid>_hero.png   1920x620  the banner on the game's page
//!   <appid>_logo.png   640x360   the title Steam puts over the banner
//!   <appid>_icon.png   512x512   the icon: shortcuts.vdf's "icon" names it, as no file name does
//!
//! The launcher's shortcut is the one that runs this AppImage, or one whose program or name says XI
//! on Anything. Art a player set themselves stays until the next version; an empty icon is filled in
//! at every start, since Steam, running, writes shortcuts.vdf again from what it read when it started.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::fs;
use std::path::{Path, PathBuf};

const ART: [(&str, &[u8]); 4] = [
    ("p.png", include_bytes!("../../resources/steam/p.png")),
    (".png", include_bytes!("../../resources/steam/wide.png")),
    ("_hero.png", include_bytes!("../../resources/steam/hero.png")),
    ("_logo.png", include_bytes!("../../resources/steam/logo.png")),
];
const ICON: &[u8] = include_bytes!("../../resources/steam/icon.png");

/// What the stamp file (in the launcher's config folder) records: the version that set the art, and
/// the shortcuts it set it for (<user folder>/<appid>).
const STAMP: &str = "steam-art";

/// Sets the art for every Steam user's launcher shortcut, unless this version already has. Nothing
/// when Steam is not installed or the launcher was not added to it.
pub fn apply(config_dir: &Path, version: &str) {
    let stamp_path = config_dir.join(STAMP);
    let stamp = fs::read_to_string(&stamp_path).unwrap_or_default();
    let mut lines = stamp.lines();
    let same_version = lines.next() == Some(version);
    let mut done: Vec<String> = if same_version { lines.map(str::to_owned).collect() } else { Vec::new() };
    let before = done.len();

    for user in user_dirs() {
        let config = user.join("config");
        let vdf_path = config.join("shortcuts.vdf");
        let Ok(data) = fs::read(&vdf_path) else { continue };
        let Some(mut doc) = vdf::parse(&data) else { continue };
        let grid = config.join("grid");
        let mut changed = false;
        for shortcut in shortcuts(&mut doc.root) {
            if !is_launcher(shortcut) {
                continue;
            }
            let appid = app_id(shortcut);
            let key = format!("{}/{appid}", user.display());
            let icon = grid.join(format!("{appid}_icon.png"));
            let fresh = !done.contains(&key);
            if fresh {
                if fs::create_dir_all(&grid).is_err() {
                    continue;
                }
                let mut ok = ART.iter().all(|(suffix, bytes)| write_if_changed(&grid.join(format!("{appid}{suffix}")), bytes));
                ok &= write_if_changed(&icon, ICON);
                if ok {
                    done.push(key);
                }
            }
            let icon_str = icon.to_string_lossy().into_owned();
            let current = shortcut.get_str("icon").unwrap_or_default();
            if icon.is_file() && current != icon_str && (fresh || current.is_empty()) {
                shortcut.set_str("icon", &icon_str);
                changed = true;
            }
        }
        if changed {
            let tmp = config.join("shortcuts.vdf.xi-tmp");
            if fs::write(&tmp, vdf::write(&doc)).is_ok() {
                let _ = fs::rename(&tmp, &vdf_path);
            }
        }
    }

    if !same_version || done.len() != before {
        let _ = fs::create_dir_all(config_dir);
        let _ = fs::write(&stamp_path, std::iter::once(version.to_owned()).chain(done).collect::<Vec<_>>().join("\n"));
    }
}

/// Every Steam user's folder (userdata/<id>), wherever Steam is: its own install, the ~/.steam link
/// to it, or the Flatpak's.
fn user_dirs() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let mut roots: Vec<PathBuf> = Vec::new();
    for r in [".local/share/Steam", ".steam/steam", ".steam/root", ".var/app/com.valvesoftware.Steam/.local/share/Steam"] {
        if let Ok(r) = home.join(r).canonicalize() {
            if !roots.contains(&r) {
                roots.push(r);
            }
        }
    }
    let mut users = Vec::new();
    for root in roots {
        let Ok(entries) = fs::read_dir(root.join("userdata")) else { continue };
        for e in entries.flatten() {
            // "0" and "anonymous" are not users
            let name = e.file_name().to_string_lossy().into_owned();
            if name != "0" && name.chars().all(|c| c.is_ascii_digit()) {
                users.push(e.path());
            }
        }
    }
    users
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> bool {
    if fs::read(path).is_ok_and(|b| b == bytes) {
        return true;
    }
    fs::write(path, bytes).is_ok()
}

/// The shortcuts in shortcuts.vdf: {"shortcuts": {"0": {...}, "1": {...}}}
fn shortcuts(root: &mut vdf::Map) -> impl Iterator<Item = &mut vdf::Map> {
    root.get_map_mut("shortcuts").into_iter().flat_map(|s| s.0.iter_mut()).filter_map(|(_, v)| match v {
        vdf::Value::Map(m) => Some(m),
        _ => None,
    })
}

/// The program a shortcut runs, without the quotes Steam puts around it.
fn exe(shortcut: &vdf::Map) -> String {
    shortcut.get_str("exe").unwrap_or_default().trim().trim_matches('"').to_owned()
}

fn is_launcher(shortcut: &vdf::Map) -> bool {
    let exe = exe(shortcut);
    if let Some(appimage) = std::env::var_os("APPIMAGE").filter(|a| !a.is_empty()) {
        let same = |a: &Path, b: &Path| a == b || a.canonicalize().ok().is_some_and(|a| b.canonicalize().ok() == Some(a));
        if same(Path::new(&exe), Path::new(&appimage)) {
            return true;
        }
    }
    let file = Path::new(&exe).file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = shortcut.get_str("appname").unwrap_or_default().to_lowercase();
    file.contains("xi-on-anything") || file.contains("xi_on_anything") || name.contains("xi on anything")
}

/// The shortcut's app id: the one Steam stored, else the one it works out from the program and name
/// (CRC-32 of the two, top bit set), as older Steam clients did.
fn app_id(shortcut: &vdf::Map) -> u32 {
    if let Some(id) = shortcut.get_int("appid").filter(|&id| id != 0) {
        return id as u32;
    }
    let mut crc = flate2::Crc::new();
    crc.update(shortcut.get_str("exe").unwrap_or_default().as_bytes());
    crc.update(shortcut.get_str("appname").unwrap_or_default().as_bytes());
    crc.sum() | 0x8000_0000
}

/// Steam's binary VDF: a map is 0x00 <name> ... 0x08; 0x01 <name> <string>, 0x02 <name> <i32 le>,
/// 0x03 a float, 0x07 and 0x0a 8 bytes; names and strings end with a NUL. Values kept as they were
/// read, so writing gives back the same bytes but for what was changed.
mod vdf {
    pub enum Value {
        Map(Map),
        Str(Vec<u8>),
        Int(i32),
        /// a type this does not look into, and its bytes
        Other(u8, Vec<u8>),
    }

    pub struct Map(pub Vec<(Vec<u8>, Value)>);

    impl Map {
        fn get(&self, key: &str) -> Option<&Value> {
            self.0.iter().find(|(k, _)| k.eq_ignore_ascii_case(key.as_bytes())).map(|(_, v)| v)
        }
        pub fn get_map_mut(&mut self, key: &str) -> Option<&mut Map> {
            self.0.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key.as_bytes())).and_then(|(_, v)| match v {
                Value::Map(m) => Some(m),
                _ => None,
            })
        }
        pub fn get_str(&self, key: &str) -> Option<String> {
            match self.get(key)? {
                Value::Str(s) => Some(String::from_utf8_lossy(s).into_owned()),
                _ => None,
            }
        }
        pub fn get_int(&self, key: &str) -> Option<i32> {
            match self.get(key)? {
                Value::Int(i) => Some(*i),
                _ => None,
            }
        }
        /// Sets a string, keeping the key's spelling when it is there already.
        pub fn set_str(&mut self, key: &str, value: &str) {
            let v = Value::Str(value.as_bytes().to_vec());
            match self.0.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key.as_bytes())) {
                Some((_, old)) => *old = v,
                None => self.0.push((key.as_bytes().to_vec(), v)),
            }
        }
    }

    struct Reader<'a> {
        data: &'a [u8],
        at: usize,
    }

    impl Reader<'_> {
        fn byte(&mut self) -> Option<u8> {
            let b = *self.data.get(self.at)?;
            self.at += 1;
            Some(b)
        }
        fn bytes(&mut self, n: usize) -> Option<Vec<u8>> {
            let b = self.data.get(self.at..self.at + n)?.to_vec();
            self.at += n;
            Some(b)
        }
        fn cstr(&mut self) -> Option<Vec<u8>> {
            let end = self.data[self.at..].iter().position(|&b| b == 0)?;
            let s = self.data[self.at..self.at + end].to_vec();
            self.at += end + 1;
            Some(s)
        }
        fn map(&mut self) -> Option<Map> {
            let mut m = Vec::new();
            loop {
                let t = self.byte()?;
                if t == 0x08 {
                    return Some(Map(m));
                }
                let key = self.cstr()?;
                let v = match t {
                    0x00 => Value::Map(self.map()?),
                    0x01 => Value::Str(self.cstr()?),
                    0x02 => Value::Int(i32::from_le_bytes(self.bytes(4)?.try_into().ok()?)),
                    0x03 | 0x04 | 0x06 => Value::Other(t, self.bytes(4)?),
                    0x07 | 0x0a => Value::Other(t, self.bytes(8)?),
                    _ => return None,
                };
                m.push((key, v));
            }
        }
    }

    /// The file: its top map, and the end markers after it (kept as they were).
    pub struct Doc {
        pub root: Map,
        tail: Vec<u8>,
    }

    /// None when it is not VDF this can read (the file is then left alone).
    pub fn parse(data: &[u8]) -> Option<Doc> {
        let mut r = Reader { data, at: 0 };
        let root = r.map()?;
        let tail = data[r.at..].to_vec();
        tail.iter().all(|&b| b == 0x08).then_some(Doc { root, tail })
    }

    fn write_map(m: &Map, out: &mut Vec<u8>) {
        for (k, v) in &m.0 {
            let (t, body): (u8, Vec<u8>) = match v {
                Value::Map(inner) => {
                    let mut b = Vec::new();
                    write_map(inner, &mut b);
                    (0x00, b)
                }
                Value::Str(s) => (0x01, [s.as_slice(), &[0]].concat()),
                Value::Int(i) => (0x02, i.to_le_bytes().to_vec()),
                Value::Other(t, b) => (*t, b.clone()),
            };
            out.push(t);
            out.extend_from_slice(k);
            out.push(0);
            out.extend(body);
        }
        out.push(0x08);
    }

    pub fn write(doc: &Doc) -> Vec<u8> {
        let mut out = Vec::new();
        write_map(&doc.root, &mut out);
        out.extend(&doc.tail);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shortcuts.vdf as Steam writes one: one shortcut, with tags.
    fn sample(appid: Option<i32>, icon: &str) -> Vec<u8> {
        let mut d = vec![0x00];
        d.extend(b"shortcuts\0\x000\0");
        if let Some(id) = appid {
            d.extend(b"\x02appid\0");
            d.extend(id.to_le_bytes());
        }
        d.extend(b"\x01AppName\0XI on Anything\0");
        d.extend(b"\x01Exe\0\"/home/deck/Applications/XI-on-Anything-linux-x86_64.AppImage\"\0");
        d.extend(b"\x01icon\0");
        d.extend(icon.as_bytes());
        d.push(0);
        d.extend(b"\x02LastPlayTime\0\x01\x02\x03\x04");
        d.extend(b"\x00tags\0\x010\0favorite\0\x08");
        d.extend(b"\x08\x08\x08\x08");
        d
    }

    #[test]
    fn reads_and_writes_back_the_same_bytes() {
        let data = sample(Some(-1_234_567), "");
        let doc = vdf::parse(&data).expect("parses");
        assert_eq!(vdf::write(&doc), data);
    }

    #[test]
    fn finds_the_launcher_and_its_app_id() {
        let mut doc = vdf::parse(&sample(Some(-1_234_567), "")).unwrap();
        let s = shortcuts(&mut doc.root).next().unwrap();
        assert!(is_launcher(s));
        assert_eq!(app_id(s), (-1_234_567i32) as u32);
        assert_eq!(exe(s), "/home/deck/Applications/XI-on-Anything-linux-x86_64.AppImage");
    }

    #[test]
    fn works_out_an_app_id_steam_did_not_store() {
        let mut doc = vdf::parse(&sample(None, "")).unwrap();
        let s = shortcuts(&mut doc.root).next().unwrap();
        let mut crc = flate2::Crc::new();
        crc.update(b"\"/home/deck/Applications/XI-on-Anything-linux-x86_64.AppImage\"XI on Anything");
        assert_eq!(app_id(s), crc.sum() | 0x8000_0000);
    }

    #[test]
    fn sets_the_icon_keeping_the_rest() {
        let mut doc = vdf::parse(&sample(Some(7), "")).unwrap();
        shortcuts(&mut doc.root).next().unwrap().set_str("icon", "/x/7_icon.png");
        assert_eq!(vdf::write(&doc), sample(Some(7), "/x/7_icon.png"));
    }

    #[test]
    fn sets_the_art_once_per_version() {
        let home = std::env::temp_dir().join(format!("xi-steamart-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let config = home.join(".local/share/Steam/userdata/12345/config");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("shortcuts.vdf"), sample(Some(7), "")).unwrap();
        std::env::set_var("HOME", &home);
        let ours = home.join("launcher");

        apply(&ours, "0.2.4");
        let grid = home.join(".local/share/Steam/userdata/12345/config/grid").canonicalize().unwrap();
        for f in ["7p.png", "7.png", "7_hero.png", "7_logo.png", "7_icon.png"] {
            assert!(grid.join(f).is_file(), "{f}");
        }
        let icon = grid.join("7_icon.png").to_string_lossy().into_owned();
        assert_eq!(fs::read(config.join("shortcuts.vdf")).unwrap(), sample(Some(7), &icon));

        // the player's own art stays for this version; an icon Steam emptied comes back
        fs::write(grid.join("7p.png"), b"mine").unwrap();
        fs::write(config.join("shortcuts.vdf"), sample(Some(7), "")).unwrap();
        apply(&ours, "0.2.4");
        assert_eq!(fs::read(grid.join("7p.png")).unwrap(), b"mine");
        assert_eq!(fs::read(config.join("shortcuts.vdf")).unwrap(), sample(Some(7), &icon));

        // the next version sets it again
        apply(&ours, "0.2.5");
        assert_eq!(fs::read(grid.join("7p.png")).unwrap(), ART[0].1);
        let _ = fs::remove_dir_all(&home);
    }
}
