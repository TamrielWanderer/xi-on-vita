//! The launcher's art - wallpapers/ and portraits/ at the top of the repository, bundled as
//! resources - served to the window as art://localhost/<folder>/<file> (http://art.localhost/...
//! on Windows), so the pictures stay where they are kept instead of being copied into ui/.

use std::fs;
use std::path::{Path, PathBuf};
use tauri::http::{Request, Response};
use tauri::{AppHandle, Manager};

pub const FOLDERS: [&str; 2] = ["wallpapers", "portraits"];

/// Where the folders are: the bundle's resources, else the repository (a development run).
pub fn root(app: &AppHandle) -> PathBuf {
    app.path()
        .resource_dir()
        .ok()
        .filter(|d| d.join("wallpapers").is_dir())
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."))
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}

/// A file under the art folders, by its path there (wallpapers/Default.jpeg). Android keeps the
/// bundle's resources in the APK's assets, which are no folder on disk: read through the
/// AssetManager there.
pub fn read(app: &AppHandle, rel: &str) -> Option<Vec<u8>> {
    #[cfg(target_os = "android")]
    {
        let _ = app;
        crate::android_game::asset(rel)
    }
    #[cfg(not(target_os = "android"))]
    fs::read(root(app).join(rel)).ok()
}

/// The names in one art folder (top level), as read() finds them.
fn names_in(app: &AppHandle, folder: &str) -> Vec<String> {
    #[cfg(target_os = "android")]
    {
        let _ = app;
        crate::android_game::asset_list(folder)
    }
    #[cfg(not(target_os = "android"))]
    fs::read_dir(root(app).join(folder))
        .map(|d| {
            d.filter_map(|e| e.ok())
                .filter(|e| e.path().is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// One file from one of FOLDERS; anything else, or a path that climbs out, is not found.
pub fn serve(app: &AppHandle, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let rel = request.uri().path().trim_start_matches('/');
    let rel = percent_decode(rel);
    let ok = rel.split('/').next().is_some_and(|f| FOLDERS.contains(&f))
        && !rel.split('/').any(|p| p.is_empty() || p == "." || p == "..");
    let path = Path::new(&rel);
    match ok.then(|| read(app, &rel)).flatten() {
        Some(data) => Response::builder()
            .header("Content-Type", content_type(path))
            .header("Cache-Control", "max-age=3600")
            .body(data)
            .unwrap(),
        None => Response::builder().status(404).body(Vec::new()).unwrap(),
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

/// The pictures in one of FOLDERS (top level only), sorted by name.
pub fn list(app: &AppHandle, folder: &str) -> Vec<String> {
    if !FOLDERS.contains(&folder) {
        return Vec::new();
    }
    let mut names: Vec<String> =
        names_in(app, folder).into_iter().filter(|n| content_type(Path::new(n)).starts_with("image/")).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// One group of portrait faces (a game or an artist's set), as the Settings sheet shows it.
#[derive(serde::Serialize)]
pub struct PortraitGroup {
    pub title: String,
    pub faces: Vec<Face>,
}

#[derive(serde::Serialize)]
pub struct Face {
    /// The file in portraits/faces/.
    pub file: String,
    pub name: String,
    pub credit: String,
}

/// portraits/portrait_faces.csv (file, hnf, slot, group_title, face_name, credit) as groups, in
/// portrait_groups.csv's group_order (the default face first). A group's faces keep
/// the file's order, though they may come from several sheets.
pub fn portrait_groups(app: &AppHandle) -> Vec<PortraitGroup> {
    groups_in(|name| read(app, &format!("portraits/{name}")).and_then(|b| String::from_utf8(b).ok()))
}

fn groups_in(text: impl Fn(&str) -> Option<String>) -> Vec<PortraitGroup> {
    let rows = |name: &str| -> Vec<Vec<String>> {
        text(name).map(|s| csv_rows(&s).into_iter().skip(1).collect()).unwrap_or_default()
    };
    let mut order: Vec<(String, u32)> = Vec::new();
    for r in rows("portrait_groups.csv") {
        if let (Some(title), Some(n)) = (r.get(1), r.get(4).and_then(|n| n.parse().ok())) {
            if !order.iter().any(|(t, _)| t == title) {
                order.push((title.clone(), n));
            }
        }
    }
    let mut groups: Vec<PortraitGroup> = Vec::new();
    for r in rows("portrait_faces.csv") {
        let [file, _, slot, title, name, credit] = &r[..] else { continue };
        let default = title == "(default portrait)";
        let title = if default { "Default".to_string() } else { title.clone() };
        let name = match (name.is_empty(), default) {
            (false, _) => name.clone(),
            (true, true) => "Default".to_string(),
            (true, false) => format!("{title} {slot}"),
        };
        let face = Face { file: file.clone(), name, credit: credit.clone() };
        match groups.iter_mut().find(|g| g.title == title) {
            Some(g) => g.faces.push(face),
            None => groups.push(PortraitGroup { title, faces: vec![face] }),
        }
    }
    let rank = |g: &PortraitGroup| order.iter().find(|(t, _)| *t == g.title).map_or(0, |(_, n)| *n);
    groups.sort_by_key(rank);
    groups
}

/// Comma-separated rows with "quoted, fields" and "" for a quote; a leading BOM is dropped.
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let (mut row, mut field, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => row.push(std::mem::take(&mut field)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

