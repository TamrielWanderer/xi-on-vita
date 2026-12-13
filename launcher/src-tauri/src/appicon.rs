//! Keeps the app's icon and name current after an install or an update.
//!
//! An update replaces the app in place, and macOS and Windows keep showing
//! the icon they cached for the old one. The first time each version runs,
//! the launcher tells the system to read it again. Players cannot be asked
//! to clear the cache themselves: that needs an administrator and a logout.
//!
//! On macOS the app was "XI on Mac.app" up to 0.4.2. Tauri's updater keeps
//! the folder's old name, so the launcher renames itself to
//! "XI on Anything.app" and starts again from there, once.

#![cfg_attr(mobile, allow(dead_code))]

use std::fs;
use std::path::Path;
use std::process::Command;

/// The version that last refreshed the icon, in the config folder.
const STAMP: &str = "icon-refresh";

/// Refreshes the icon unless this version already has. A failed refresh
/// leaves no stamp, so the next start tries again.
pub fn refresh(config_dir: &Path, version: &str) {
    let stamp = config_dir.join(STAMP);
    if fs::read_to_string(&stamp).is_ok_and(|v| v.trim() == version) {
        return;
    }
    if refresh_system() {
        let _ = fs::create_dir_all(config_dir);
        let _ = fs::write(&stamp, version);
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::path::PathBuf;

    pub const OLD_NAME: &str = "XI on Mac.app";
    pub const NEW_NAME: &str = "XI on Anything.app";
    pub const LSREGISTER: &str = concat!(
        "/System/Library/Frameworks/CoreServices.framework",
        "/Frameworks/LaunchServices.framework/Support/lsregister"
    );

    /// The .app this runs from (<app>/Contents/MacOS/<exe>). None under
    /// `cargo tauri dev`, which runs a bare binary.
    pub fn bundle() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let app = exe.parent()?.parent()?.parent()?;
        (app.extension()? == "app").then(|| app.to_path_buf())
    }
}

/// macOS: renames "XI on Mac.app" to "XI on Anything.app" and opens the
/// renamed app, which then runs in this one's place. Call it first thing,
/// before Tauri: a running app's paths (its resources, the updater's
/// target) are fixed at launch, so it must not carry on from the old name.
/// Returns true when this process should exit.
#[cfg(target_os = "macos")]
pub fn rename_and_relaunch() -> bool {
    let Some(app) = mac::bundle() else { return false };
    if app.file_name().map_or(true, |n| n != mac::OLD_NAME) {
        return false;
    }
    let renamed = app.with_file_name(mac::NEW_NAME);
    // A separate install under the new name wins; this one stays as it is.
    if renamed.exists() || fs::rename(&app, &renamed).is_err() {
        return false;
    }
    let _ = Command::new(mac::LSREGISTER).arg("-u").arg(&app).status();
    // -n: a new instance, as this one is still running
    let opened = Command::new("/usr/bin/open")
        .arg("-n")
        .arg(&renamed)
        .status()
        .is_ok_and(|s| s.success());
    if !opened {
        // Carry on from the old name rather than from a path that is gone.
        let _ = fs::rename(&renamed, &app);
    }
    opened
}

#[cfg(not(target_os = "macos"))]
pub fn rename_and_relaunch() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn refresh_system() -> bool {
    let Some(app) = mac::bundle() else { return true };
    // A new modification date makes Finder and the Dock read the icon again.
    let _ = Command::new("/usr/bin/touch").arg(&app).status();
    Command::new(mac::LSREGISTER)
        .arg("-f")
        .arg(&app)
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(windows)]
fn refresh_system() -> bool {
    use std::os::windows::process::CommandExt;
    // Rebuilds Explorer's icon cache for this user. No administrator needed.
    Command::new("ie4uinit.exe")
        .arg("-show")
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn refresh_system() -> bool {
    true
}
