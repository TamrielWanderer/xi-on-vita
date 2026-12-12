//! The game on an iPhone or iPad, from this Mac (macOS only).
//!
//! A phone can't build the recompiled client, and its code is made from the player's own game files,
//! so it is never shipped: this Mac builds it from the same sources and install as the desktop client
//! (installer.rs), signs it with the player's Apple ID, installs it over USB or Wi-Fi, and copies the
//! game's files into the app's Documents. xi-on-anything's tools/build_ios.py does the build, the
//! signing and the install (`install --device`); this module checks what it needs, runs it and
//! reports how it goes.
//!
//! What only the player can do (install Xcode, sign in to it, turn on Developer Mode, trust this
//! Mac and the developer), checks() names, with how.
//!
//! The account provider's sign-in is in the app only when the provider has its client for phones at
//! hand (`phone.ok`, docs/provider.md). Without a provider the app signs in to LandSandBoat servers
//! only.

use crate::installer::{self, Progress, Source};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The app id of a build here, unless the player names their own (a free Apple account can only
/// sign an id of its own team).
pub const DEFAULT_BUNDLE_ID: &str = "com.rubymatrix.xionanything";

#[derive(Serialize, Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// "iPhone 16 Pro"
    pub model: String,
    pub os: String,
    /// reachable now (cable or Wi-Fi)
    pub connected: bool,
    /// Settings > Privacy & Security > Developer Mode; None when the device didn't say
    pub developer_mode: Option<bool>,
}

/// One thing a phone build needs, and what to do when it is missing.
#[derive(Serialize, Clone)]
pub struct Check {
    pub key: &'static str,
    pub ok: bool,
    pub title: String,
    /// what is there, or what to do
    pub detail: String,
    /// a link the window can open for it (the App Store page, say)
    pub link: Option<String>,
    /// something the launcher can do about it itself, a button beside it: (command, its label)
    /// (android.rs: "android_get_tools", "Get them")
    pub action: Option<(&'static str, &'static str)>,
}

#[derive(Serialize, Clone)]
pub struct Status {
    pub checks: Vec<Check>,
    pub devices: Vec<Device>,
    /// every check passes: the build can run
    pub ready: bool,
    /// the app will have the provider's sign-in
    pub provider: bool,
    /// the game build the app would be made for (generated/build.json's label)
    pub game_build: Option<String>,
    /// the app ids this Mac can sign (its unexpired provisioning profiles'), the XI one first
    pub bundle_ids: Vec<String>,
}

/// The app id to build as: the one typed, else the first a profile here signs, else the default.
pub fn app_id(typed: &str) -> String {
    let t = typed.trim();
    if !t.is_empty() {
        return t.to_string();
    }
    bundle_ids().into_iter().next().unwrap_or_else(|| DEFAULT_BUNDLE_ID.to_string())
}

/// The app ids Xcode's unexpired provisioning profiles cover (without the team prefix), the ones
/// that look like this app's first: what a build can be signed as (build_ios.py's find_profile).
pub fn bundle_ids() -> Vec<String> {
    let now = run("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"]).unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let tmp = std::env::temp_dir().join(format!("xi-profile-{}.plist", std::process::id()));
    let mut ids: Vec<String> = Vec::new();
    for dir in ["Library/Developer/Xcode/UserData/Provisioning Profiles", "Library/MobileDevice/Provisioning Profiles"] {
        let Ok(entries) = std::fs::read_dir(home.join(dir)) else { continue };
        for e in entries.flatten() {
            let Ok(out) = Command::new("security").args(["cms", "-D", "-i"]).arg(e.path()).output() else { continue };
            if !out.status.success() || std::fs::write(&tmp, &out.stdout).is_err() {
                continue;
            }
            let key = |k: &str| {
                let t = tmp.to_string_lossy().into_owned();
                run("plutil", &["-extract", k, "raw", "-o", "-", &t])
            };
            let (Some(app), Some(expires)) = (key("Entitlements.application-identifier"), key("ExpirationDate")) else {
                continue;
            };
            // "TEAMID.com.you.app"; a wildcard (a paid team's "*") signs no particular id
            let id = app.split_once('.').map_or(app.as_str(), |(_, id)| id).to_string();
            if expires.as_str() > now.as_str() && !id.contains('*') && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    ids.sort_by_key(|id| (!id.to_ascii_lowercase().contains("xionanything"), id.clone()));
    ids
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The sources a phone build uses: the desktop client's (installer::source), or XI_PHONE_SOURCE's
/// checkout (a branch not on main yet), which is never fetched into.
pub(crate) fn source() -> Source {
    match std::env::var_os("XI_PHONE_SOURCE").filter(|s| !s.is_empty()) {
        Some(dir) => Source { dir: PathBuf::from(dir), owned: false },
        None => installer::source(),
    }
}

/// What the account provider says about a phone build from `src`: whether it can take part, why not,
/// and the environment it needs. With no provider there is nothing to add, and the build goes ahead
/// with LandSandBoat sign-in only.
pub(crate) struct ProviderBuild {
    pub ok: bool,
    pub detail: String,
    pub env: Vec<(String, String)>,
}

pub(crate) fn provider_build(src: &Source) -> ProviderBuild {
    if !crate::provider::available() {
        return ProviderBuild { ok: true, detail: "Not included: the app signs in to LandSandBoat servers.".into(), env: Vec::new() };
    }
    let args = serde_json::json!({ "source_dir": src.dir.to_string_lossy() });
    let check = crate::provider::call("phone.ok", args.clone());
    let env: Vec<(String, String)> = crate::provider::call("phone.env", args)
        .ok()
        .and_then(|v| v["env"].as_object().cloned())
        .map(|m| m.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_string()))).collect())
        .unwrap_or_default();
    match check {
        Ok(v) if v["ok"].as_bool().unwrap_or(false) => {
            ProviderBuild { ok: true, detail: v["detail"].as_str().unwrap_or("Included.").to_string(), env }
        }
        Ok(v) => ProviderBuild { ok: false, detail: v["detail"].as_str().unwrap_or("Not available here.").to_string(), env },
        Err(e) => ProviderBuild { ok: false, detail: e, env },
    }
}

/// The Python setup.py made for the desktop client (with the recompiler's packages): the sources'
/// own, else the desktop client's (an XI_PHONE_SOURCE checkout has none).
fn python(src: &Source) -> PathBuf {
    let own = src.dir.join(".venv/bin/python3");
    if own.exists() {
        return own;
    }
    installer::source().dir.join(".venv/bin/python3")
}

/// The game build the sources are prepared for (generated/build.json), as installer.rs reads it.
pub(crate) fn prepared_build(src: &Source) -> Option<String> {
    let text = std::fs::read_to_string(src.dir.join("generated/build.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("build")?.as_str().map(str::to_string)
}

/// The iPhones and iPads this Mac knows (paired with Xcode), not the simulators.
pub fn devices() -> Result<Vec<Device>, String> {
    if !cfg!(target_os = "macos") {
        return Ok(Vec::new());
    }
    let out = std::env::temp_dir().join(format!("xi-devices-{}.json", std::process::id()));
    let ok = Command::new("xcrun")
        .args(["devicectl", "list", "devices", "--json-output"])
        .arg(&out)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let text = std::fs::read_to_string(&out).unwrap_or_default();
    let _ = std::fs::remove_file(&out);
    if !ok {
        return Err("Xcode's device tools (devicectl) didn't answer.".into());
    }
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let list = v.pointer("/result/devices").and_then(|d| d.as_array()).cloned().unwrap_or_default();
    let s = |d: &serde_json::Value, paths: &[&str]| {
        paths.iter().find_map(|p| d.pointer(p).and_then(|x| x.as_str()).map(str::to_string)).unwrap_or_default()
    };
    // A simulator says reality "simulated" (and visibilityClass "simulators"); a real device may say
    // "physical" or nothing at all. A plugged-in device reads "disconnected" until something opens
    // its tunnel; its transport (wired, localNetwork) is what says it is reachable.
    Ok(list
        .iter()
        .filter(|d| {
            s(d, &["/properties/hardware/reality", "/hardwareProperties/reality"]) != "simulated"
                && s(d, &["/visibilityClass", "/properties/state/visibilityClass"]) != "simulators"
        })
        .map(|d| Device {
            id: s(d, &["/identifier"]),
            name: s(d, &["/properties/state/name", "/deviceProperties/name"]),
            model: {
                let m = s(d, &["/properties/hardware/marketingName", "/hardwareProperties/marketingName"]);
                if m.is_empty() { s(d, &["/hardwareProperties/deviceType", "/properties/hardware/deviceType"]) } else { m }
            },
            os: s(d, &["/properties/software/osVersionNumber/stringValue", "/deviceProperties/osVersionNumber"]),
            connected: s(d, &["/properties/connection/state", "/connectionProperties/tunnelState"]) == "connected"
                || !s(d, &["/properties/connection/transportType", "/connectionProperties/transportType"]).is_empty(),
            developer_mode: match s(d, &["/deviceProperties/developerModeStatus"]).as_str() {
                "enabled" => Some(true),
                "disabled" => Some(false),
                _ => None,
            },
        })
        .collect())
}

/// What a phone build needs, in the order to fix it.
pub fn status() -> Status {
    let mut checks = Vec::new();
    if !cfg!(target_os = "macos") {
        checks.push(Check {
            key: "mac",
            ok: false,
            title: "A Mac".into(),
            detail: "Building for iPhone and iPad needs Xcode, which runs only on a Mac.".into(),
            link: None,
            action: None,
        });
        return Status { checks, devices: Vec::new(), ready: false, provider: false, game_build: None, bundle_ids: Vec::new() };
    }
    let src = source();

    // Xcode itself, not only its command line tools: they have no iOS SDK
    let dev_dir = run("xcode-select", &["-p"]).unwrap_or_default();
    let xcode = dev_dir.contains(".app/Contents/Developer");
    checks.push(Check {
        key: "xcode",
        ok: xcode,
        title: "Xcode".into(),
        detail: if xcode {
            dev_dir.trim_end_matches("/Contents/Developer").to_string()
        } else if Path::new("/Applications/Xcode.app").is_dir() {
            "Xcode is installed but not selected: open it once, or run sudo xcode-select -s /Applications/Xcode.app".into()
        } else {
            "Install Xcode from the App Store (free, about 10 GB), then open it once.".into()
        },
        link: (!xcode).then(|| "macappstore://apps.apple.com/app/id497799835".into()),
        action: None,
    });

    let sdk = xcode && run("xcrun", &["--sdk", "iphoneos", "--show-sdk-path"]).is_some();
    checks.push(Check {
        key: "ios_sdk",
        ok: sdk,
        title: "The iOS platform for Xcode".into(),
        detail: if sdk {
            "Installed".into()
        } else {
            "In Xcode: Settings > Components, get iOS (or run xcodebuild -downloadPlatform iOS).".into()
        },
        link: None,
        action: None,
    });

    let identity = run("security", &["find-identity", "-v", "-p", "codesigning"])
        .and_then(|o| o.lines().find(|l| l.contains("Apple Development:")).map(str::to_string));
    checks.push(Check {
        key: "signing",
        ok: identity.is_some(),
        title: "Your Apple ID in Xcode".into(),
        detail: match &identity {
            Some(l) => l.split('"').nth(1).unwrap_or("Apple Development").to_string(),
            None => "In Xcode: Settings > Accounts, add your Apple ID (a free one works; its apps run 7 days \
                     between installs), then Manage Certificates > + > Apple Development."
                .into(),
        },
        link: None,
        action: None,
    });

    let python_ok = Command::new(python(&src))
        .args(["-c", "import capstone, pefile"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let game_build = prepared_build(&src);
    let prepared = python_ok && game_build.is_some();
    checks.push(Check {
        key: "client",
        ok: prepared,
        title: "The game client on this Mac".into(),
        detail: match &game_build {
            Some(b) if python_ok => format!("Prepared for the game build {b}, from {}", src.dir.display()),
            _ => "Install the client for one of your accounts first (Accounts > Edit > Client > Install): the \
                  phone's app is built from the same files."
                .into(),
        },
        link: None,
        action: None,
    });

    let devices = devices().unwrap_or_default();
    let reachable = devices.iter().any(|d| d.connected);
    checks.push(Check {
        key: "device",
        ok: reachable,
        title: "Your iPhone or iPad".into(),
        detail: if reachable {
            "Connected".into()
        } else if devices.is_empty() {
            "Connect it with a cable and unlock it, tap Trust on it, then open Xcode's Window > Devices and \
             Simulators once so Xcode pairs with it."
                .into()
        } else {
            "Paired but not reachable: connect it with a cable (or join this Mac's Wi-Fi) and unlock it.".into()
        },
        link: None,
        action: None,
    });

    let dev_mode_off = devices.iter().any(|d| d.connected && d.developer_mode == Some(false));
    checks.push(Check {
        key: "developer_mode",
        ok: reachable && !dev_mode_off,
        title: "Developer Mode on the phone".into(),
        detail: if dev_mode_off {
            "On the phone: Settings > Privacy & Security > Developer Mode, turn it on and restart.".into()
        } else if devices.iter().any(|d| d.connected && d.developer_mode == Some(true)) {
            "On".into()
        } else if reachable {
            "The phone says once it is in use: if the install stops, turn it on in Settings > Privacy & \
             Security > Developer Mode and restart."
                .into()
        } else {
            "Turned on in Settings > Privacy & Security > Developer Mode once the phone is connected.".into()
        },
        link: None,
        action: None,
    });

    let bundle_ids = bundle_ids();
    checks.push(Check {
        key: "app_id",
        ok: !bundle_ids.is_empty(),
        title: "An app id for your Apple account".into(),
        detail: match bundle_ids.first() {
            Some(id) => format!("{id} (a profile Xcode made for your team)"),
            None => "Once, in Xcode: File > New > Project > iOS App, any name, with the Bundle Identifier \
                     com.<yourname>.xionanything and your team picked. Connect your phone, pick it at the top, \
                     press Run: Xcode makes the profile. Then Check again."
                .into(),
        },
        link: None,
        action: None,
    });

    // never an app without the provider's sign-in when there is one: installed over one with it, the
    // player loses it
    let built = provider_build(&src);
    checks.push(Check {
        key: "provider",
        ok: built.ok,
        title: "The account provider's client".into(),
        detail: built.detail.clone(),
        link: None,
        action: None,
    });
    let ready = checks.iter().all(|c| c.ok);
    Status { checks, devices, ready, provider: crate::provider::available() && built.ok, game_build, bundle_ids }
}

/// Builds the app for the device named `device`, signs it as `bundle_id` and installs it there.
pub fn build_and_install(device: &str, bundle_id: &str, addons: Option<(&Path, Option<&str>)>, report: &mut dyn FnMut(Progress)) -> Result<String, String> {
    const STEPS: u32 = 4;
    // the sources first: a check below may only pass with newer ones (the provider's client)
    let src = source();
    installer::git(&src, report, 1, STEPS)?;
    let st = status();
    if let Some(c) = st.checks.iter().find(|c| !c.ok) {
        return Err(format!("{}: {}", c.title, c.detail));
    }
    let built = provider_build(&src);
    if !built.ok {
        return Err(format!("The account provider's client: {}", built.detail));
    }

    let mut cmd = Command::new(python(&src));
    cmd.current_dir(&src.dir).arg("tools/build_ios.py").arg("install").args(["--device", device, "--bundle-id", bundle_id]);
    cmd.envs(built.env);
    let mut cur = Progress { step: 2, steps: STEPS, label: "Building the app".into(), ..Default::default() };
    report(cur.clone());
    installer::run_streamed(cmd, &mut |line| {
        let t = line.trim();
        // "<group>: compiling 12 of 340" as a group starts (the files it compiles again, of all of
        // them: not a progress count); "> <command>" for each step it runs
        if let Some((group, rest)) = t.split_once(": compiling ") {
            cur.fraction = None;
            cur.detail = format!("Compiling {group} ({rest} files)");
            report(cur.clone());
        } else if let Some(c) = t.strip_prefix("> ") {
            if c.contains("devicectl device install") {
                cur = Progress { step: 3, steps: STEPS, label: format!("Installing on {device}"), ..Default::default() };
            } else if c.contains("codesign") {
                cur.label = "Signing the app".into();
                cur.fraction = None;
            }
            cur.detail = c.chars().take(120).collect();
            report(cur.clone());
        }
    })
    .map_err(|e| format!("Building for {device} failed: {e}"))?;
    // the account's addons, so the game there loads what it does here
    let with = match addons {
        Some((data, account)) => format!(" with {}", sync_addons(device, bundle_id, data, account, (4, STEPS), report)?),
        None => String::new(),
    };
    Ok(format!(
        "Installed on {device}{}{with}, for the game build {}. Open XI on Anything there to play.",
        if crate::provider::available() { ", with the provider's sign-in" } else { "" },
        st.game_build.as_deref().unwrap_or("here")
    ))
}

/// Copies the install at `game` (and the provider's companion folders beside it, when there are any) into
/// the app's Documents on the device, where the app looks for them. About 14 GB: it takes a while.
pub fn copy_game(device_id: &str, bundle_id: &str, game: &Path, report: &mut dyn FnMut(Progress)) -> Result<String, String> {
    let mut folders = vec![game.to_path_buf()];
    for name in crate::provider::companions() {
        if let Some(extra) = game.parent().map(|p| p.join(&name)).filter(|v| v.is_dir()) {
            folders.push(extra);
        }
    }
    let steps = folders.len() as u32;
    for (i, folder) in folders.iter().enumerate() {
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        report(Progress {
            step: i as u32 + 1,
            steps,
            label: format!("Copying {name} to the phone"),
            detail: "Keep the phone unlocked and connected; this can take a while.".into(),
            ..Default::default()
        });
        let mut cmd = Command::new("xcrun");
        cmd.args(["devicectl", "device", "copy", "to", "--device", device_id, "--domain-type", "appDataContainer"])
            .args(["--domain-identifier", bundle_id, "--source"])
            .arg(folder)
            .args(["--destination", &format!("Documents/{name}")]);
        installer::run_streamed(cmd, &mut |_| {}).map_err(|e| format!("Copying {name} failed: {e}"))?;
    }
    Ok("The game's files are on the phone.".into())
}

/// Opens a check's link: the App Store's, or the Android SDK's license (android.rs). The window can't
/// hand it anything else.
pub fn open_link(url: &str) -> Result<(), String> {
    if !url.starts_with("macappstore://apps.apple.com/") && url != crate::android::LICENSE_URL {
        return Err("not a link this window opens".into());
    }
    let mut cmd = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        installer::system("xdg-open")
    };
    cmd.arg(url).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

const GAME_DIR: &str = "Documents/FINAL FANTASY XI";

/// What is on a device, against what this Mac would build, and what to do about it.
#[derive(Serialize, Clone, Default)]
pub struct DeviceState {
    /// the app there: its client version (CFBundleShortVersionString) and game build (CFBundleVersion,
    /// 20261102), None when it isn't installed
    pub app_version: Option<String>,
    pub app_build: Option<String>,
    /// what a build here would be
    pub build_version: Option<String>,
    pub build_build: Option<String>,
    /// the game's files there (its version file), None when there are none
    pub game_version: Option<String>,
    /// the newest FINAL FANTASY XI (its version check), and whether the device's files are it;
    /// None when the check couldn't be made
    pub game_newest: Option<String>,
    pub game_current: Option<bool>,
    /// a sign-in on the phone found a game update that needs a new build (needs-build.json's version)
    pub needs_build_for: Option<String>,
    /// Build and install would change something
    pub needs_install: bool,
    /// one line for the window: what is there and what to do
    pub verdict: String,
    /// the game's files are there (else Copy game files, once)
    pub has_game: bool,
    /// Android: the folder they are in (its Game Location), None for the app's own files
    pub game_dir: Option<String>,
}

fn copy_from(device_id: &str, bundle_id: &str, source: &str, to: &Path) -> bool {
    Command::new("xcrun")
        .args(["devicectl", "device", "copy", "from", "--device", device_id, "--domain-type", "appDataContainer"])
        .args(["--domain-identifier", bundle_id, "--source", source, "--destination"])
        .arg(to)
        .output()
        .is_ok_and(|o| o.status.success() && to.exists())
}

/// The app installed on a device as `bundle_id`: (version, build), None when there is none.
fn installed(device_id: &str, bundle_id: &str) -> Option<(String, String)> {
    let out = std::env::temp_dir().join(format!("xi-apps-{}.json", std::process::id()));
    let ok = Command::new("xcrun")
        .args(["devicectl", "device", "info", "apps", "--device", device_id, "--bundle-id", bundle_id, "--json-output"])
        .arg(&out)
        .output()
        .is_ok_and(|o| o.status.success());
    let text = std::fs::read_to_string(&out).unwrap_or_default();
    let _ = std::fs::remove_file(&out);
    if !ok {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let app = v.pointer("/result/apps")?.as_array()?.iter().find(|a| a["bundleIdentifier"] == bundle_id)?;
    Some((app["version"].as_str().unwrap_or("").to_string(), app["bundleVersion"].as_str().unwrap_or("").to_string()))
}

/// What is on the device, and whether Build and install (or Copy game files) has anything to do.
pub fn device_state(device_id: &str, bundle_id: &str) -> DeviceState {
    let (build_version, build_build) = would_build(&source());
    let mut st = DeviceState { build_version, build_build, ..Default::default() };
    if let Some((version, build)) = installed(device_id, bundle_id) {
        st.app_version = Some(version);
        st.app_build = Some(build);
    }
    let tmp = std::env::temp_dir().join(format!("xi-phone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::create_dir_all(&tmp);
    if st.app_version.is_some() {
        let version_file = crate::provider::version_file_name();
        if !version_file.is_empty() && copy_from(device_id, bundle_id, &format!("{GAME_DIR}/{version_file}"), &tmp.join(&version_file)) {
            st.has_game = true;
            st.game_version = crate::provider::game_version_file(&tmp);
        }
        if copy_from(device_id, bundle_id, &format!("{GAME_DIR}/needs-build.json"), &tmp.join("needs-build.json")) {
            st.needs_build_for = std::fs::read_to_string(tmp.join("needs-build.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v["version"].as_str().map(str::to_string));
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);

    judge(&mut st, "this Mac");
    st
}

/// The rest of a DeviceState from what was read off the device (the app's version and build, its
/// patch.ver and needs-build.json): the game files against the newest, whether Build and
/// install has anything to do, and the verdict line. `here`: "this Mac", "this computer".
pub(crate) fn judge(st: &mut DeviceState, here: &str) {
    // the device's game files against the newest, asked of the provider: behind is fine, the phone
    // patches them itself (only what changed) at its next sign-in
    if let Some(v) = &st.game_version {
        if let Ok(newest) = crate::provider::game_newest(v, "") {
            st.game_current = Some(newest.current);
            st.game_newest = Some(newest.version);
        }
    }
    let game = match (&st.has_game, &st.game_version, &st.game_newest, st.game_current) {
        (false, ..) => " No game files there yet: Copy game files, once.".to_string(),
        (true, Some(v), _, Some(true)) => format!(" Its game files are {v}, the newest."),
        (true, Some(v), Some(n), Some(false)) => format!(
            " Its game files are {v}; the newest is {n}: Update game files copies just what changed from {here} (or the phone downloads it when it next signs in)."
        ),
        (true, Some(v), ..) => format!(" Its game files are {v} (the version check didn't answer)."),
        (true, None, ..) => " It has game files, without a version file: its next sign-in checks them all.".to_string(),
    };
    let (want_v, want_b) = (st.build_version.clone().unwrap_or_default(), st.build_build.clone().unwrap_or_default());
    (st.needs_install, st.verdict) = match (&st.app_version, &st.app_build) {
        (None, _) => (true, "XI on Anything isn't on this device yet: Build and install.".to_string()),
        _ if st.needs_build_for.is_some() => (
            true,
            format!(
                "The phone found FINAL FANTASY XI {}, which needs a new build of the app: update {here}'s game, then Build and install.",
                st.needs_build_for.as_deref().unwrap_or("")
            ),
        ),
        (Some(v), _) if !want_v.is_empty() && v != &want_v => (true, format!("The app there is {v}; {here} builds {want_v}: Build and install.")),
        (_, Some(b)) if !want_b.is_empty() && b != &want_b => (
            true,
            if b.len() == 8 && b.bytes().all(|c| c.is_ascii_digit()) {
                format!("The app there is for game build {b}; {here}'s game is {want_b}: Build and install.")
            } else {
                "The app there is from an earlier build, which didn't say its game build: Build and install.".to_string()
            },
        ),
        (Some(v), _) => (false, format!("Up to date: the app there is {v}, for {here}'s game. Nothing to build.{game}")),
    };
    if st.needs_install && st.app_version.is_some() {
        st.verdict.push_str(&game);
    }
}

/// What a build here would be: runtime.json's version, and the prepared game build's digits.
pub(crate) fn would_build(src: &Source) -> (Option<String>, Option<String>) {
    (
        std::fs::read_to_string(src.dir.join("runtime.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v["version"].as_str().map(str::to_string)),
        prepared_build(src).map(|b| b.replace('-', "")),
    )
}

fn copy_to(device_id: &str, bundle_id: &str, from: &Path, to: &str) -> Result<(), String> {
    let o = Command::new("xcrun")
        .args(["devicectl", "device", "copy", "to", "--device", device_id, "--domain-type", "appDataContainer"])
        .args(["--domain-identifier", bundle_id, "--source"])
        .arg(from)
        .args(["--destination", to])
        .output()
        .map_err(|e| e.to_string())?;
    if o.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&o.stderr);
    Err(err.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("devicectl failed").to_string())
}

/// Brings the game's files on the device up to this Mac's, as the retail update does: the Mac's
/// install first (when it is behind), then only the files the provider says changed after the device's
/// version, the files that record the version last (so a copy cut short
/// is simply done again). The device downloads nothing.
pub fn sync_game(device_id: &str, bundle_id: &str, game: &Path, report: &mut dyn FnMut(Progress)) -> Result<String, String> {
    let read = || {
        let tmp = std::env::temp_dir().join(format!("xi-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).ok()?;
        let v = copy_from(device_id, bundle_id, &format!("{GAME_DIR}/{}", crate::provider::version_file_name()), &tmp.join(crate::provider::version_file_name()))
            .then(|| crate::provider::game_version_file(&tmp))
            .flatten();
        let _ = std::fs::remove_dir_all(&tmp);
        v
    };
    sync_with(read, &mut |from, file| copy_to(device_id, bundle_id, from, &format!("{GAME_DIR}/{file}")), game, "this Mac", report)
}

/// sync_game's steps for any device: `read` its version, `copy` a file of the install at
/// `game` (its path in the game folder, with forward slashes) to the device's game folder.
pub(crate) fn sync_with(
    read: impl Fn() -> Option<String>,
    copy: &mut dyn FnMut(&Path, &str) -> Result<(), String>,
    game: &Path,
    here: &str,
    report: &mut dyn FnMut(Progress),
) -> Result<String, String> {
    const STEPS: u32 = 3;
    report(Progress { step: 1, steps: STEPS, label: "Checking the game's versions".into(), ..Default::default() });
    let Some(phone) = read() else {
        return Err("The phone has no game files (or no version file) to update: use Copy game files once.".into());
    };

    // this computer's install, up to the newest first: it is where the files come from
    let mut mac = crate::provider::game_installed(game).ok_or(format!("{here}'s game folder has no version to read."))?;
    if let Ok(newest) = crate::provider::game_newest(&mac, "") {
        if !newest.current {
            let label = format!("Updating {here}'s game to {}", newest.version);
            report(Progress { step: 1, steps: STEPS, label: label.clone(), ..Default::default() });
            crate::provider::game_update(game, "")?;
            mac = newest.version;
        }
    }
    if crate::gamever::at_least(&phone, &mac) {
        return Ok(format!("The phone's game files are already {phone}, the same as {here}'s. Nothing to copy."));
    }

    let files: Vec<(String, u64)> =
        crate::provider::game_changed_since(game, &phone)?.into_iter().filter(|(f, _)| game.join(f).is_file()).collect();
    let total: u64 = files.iter().map(|(_, n)| n).sum();
    let mut done = 0u64;
    for (i, (file, size)) in files.iter().enumerate() {
        report(Progress {
            step: 2,
            steps: STEPS,
            label: format!("Copying the update: file {} of {}", i + 1, files.len()),
            fraction: (total > 0).then(|| done as f32 / total as f32),
            detail: format!("{file} ({:.1} of {:.1} MB)", done as f64 / 1048576.0, total as f64 / 1048576.0),
        });
        copy(&game.join(file), file).map_err(|e| format!("Copying {file} failed: {e}"))?;
        done += size;
    }

    // the provider's list ends with the files that record the version, so a copy cut short is
    // simply done again
    report(Progress { step: 3, steps: STEPS, label: format!("Marking the phone's game {mac}"), ..Default::default() });
    Ok(format!(
        "The phone's game files are now {mac}: {} file{} ({:.1} MB) copied from {here}, nothing downloaded there.",
        files.len(),
        if files.len() == 1 { "" } else { "s" },
        total as f64 / 1048576.0
    ))
}

/// Where the app keeps its data in its container (SDL's pref path): signin.cfg, addons.
const APP_DATA: &str = "Library/Application Support/xi-on-anything/FFXI";
/// The same before the rename, where an app that has not started since its update still keeps it.
const OLD_APP_DATA: &str = "Library/Application Support/FFXIRecompile/FFXI";

/// The app's data folder on the device: the new one, else the old one when only that is there (the
/// game moves it to the new name at its next start, with what was copied into it).
fn app_data(device_id: &str, bundle_id: &str) -> &'static str {
    if !exists_on_device(device_id, bundle_id, APP_DATA) && exists_on_device(device_id, bundle_id, OLD_APP_DATA) {
        OLD_APP_DATA
    } else {
        APP_DATA
    }
}

fn exists_on_device(device_id: &str, bundle_id: &str, path: &str) -> bool {
    Command::new("xcrun")
        .args(["devicectl", "device", "info", "files", "--device", device_id, "--domain-type", "appDataContainer"])
        .args(["--domain-identifier", bundle_id, "--subdirectory", path])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Copies an account's enabled addons (addons::for_phone) into the app's data folder on the device,
/// with its addons.cfg, so the game there loads the same ones. An addon's settings go over only
/// where the device has none yet. A one-line summary.
pub fn sync_addons(device_id: &str, bundle_id: &str, data: &Path, account: Option<&str>, step: (u32, u32), report: &mut dyn FnMut(Progress)) -> Result<String, String> {
    let set = crate::addons::for_phone(data, account)?;
    let app_data = app_data(device_id, bundle_id);
    let total = set.folders.len() + set.settings.len() + 1;
    let mut done = 0usize;
    let mut tell = |what: &str, done: usize| {
        report(Progress {
            step: step.0,
            steps: step.1,
            label: "Copying the addons".into(),
            fraction: Some(done as f32 / total as f32),
            detail: what.to_string(),
        })
    };
    for rel in &set.folders {
        tell(rel, done);
        copy_to(device_id, bundle_id, &data.join(rel), &format!("{app_data}/{rel}")).map_err(|e| format!("Copying {rel} failed: {e}"))?;
        done += 1;
    }
    for rel in &set.settings {
        let dest = format!("{app_data}/{rel}");
        if !exists_on_device(device_id, bundle_id, &dest) {
            tell(rel, done);
            copy_to(device_id, bundle_id, &data.join(rel), &dest).map_err(|e| format!("Copying {rel} failed: {e}"))?;
        }
        done += 1;
    }
    // the account's list of what loads, last: the game reads it at its next start
    let tmp = std::env::temp_dir().join(format!("xi-addons-{}.cfg", std::process::id()));
    std::fs::write(&tmp, &set.cfg).map_err(|e| e.to_string())?;
    tell("addons.cfg", done);
    let r = copy_to(device_id, bundle_id, &tmp, &format!("{app_data}/addons.cfg"));
    let _ = std::fs::remove_file(&tmp);
    r.map_err(|e| format!("Copying addons.cfg failed: {e}"))?;
    Ok(if set.names.is_empty() { "no addons on".into() } else { format!("addons {}", set.names.join(", ")) })
}

/// Puts an account (its IDs and passwords, as JSON for host/signin.c's import_account) where the
/// app on the device reads it once at start, into its keychain. The app must have run once there
/// (its settings folder).
pub fn send_account(device_id: &str, bundle_id: &str, account: &serde_json::Value) -> Result<(), String> {
    let tmp = std::env::temp_dir().join(format!("xi-import-{}.json", std::process::id()));
    let text = account.to_string();
    {
        use std::io::Write;
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        o.mode(0o600);
        o.open(&tmp).and_then(|mut f| f.write_all(text.as_bytes())).map_err(|e| e.to_string())?;
    }
    let r = Command::new("xcrun")
        .args(["devicectl", "device", "copy", "to", "--device", device_id, "--domain-type", "appDataContainer"])
        .args(["--domain-identifier", bundle_id, "--source"])
        .arg(&tmp)
        .args(["--destination", &format!("{}/import.json", app_data(device_id, bundle_id))])
        .output();
    let _ = std::fs::write(&tmp, vec![0u8; text.len()]);
    let _ = std::fs::remove_file(&tmp);
    match r {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!(
            "The phone didn't take it (open XI on Anything there once first): {}",
            String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("")
        )),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    /// What this Mac has for a phone build, printed (XI_PHONE_SOURCE as the launcher would get it).
    #[test]
    #[ignore = "asks Xcode and devicectl about this Mac"]
    fn live_status() {
        let st = super::status();
        for c in &st.checks {
            println!("{} {:<36} {}", if c.ok { "ok " } else { "-- " }, c.title, c.detail);
        }
        for d in &st.devices {
            println!("device {} {} {} connected={} dev_mode={:?}", d.name, d.model, d.os, d.connected, d.developer_mode);
        }
        println!("ready={} provider={} build={:?}", st.ready, st.provider, st.game_build);
    }

    /// What is on the device XI_DEVICE (its identifier), against this Mac's build, printed.
    #[test]
    #[ignore = "asks the device XI_DEVICE over devicectl"]
    fn live_device_state() {
        let id = std::env::var("XI_DEVICE").expect("XI_DEVICE");
        let st = super::device_state(&id, &super::app_id(""));
        println!("app {:?} {:?} / build {:?} {:?}", st.app_version, st.app_build, st.build_version, st.build_build);
        println!("game {:?} newest {:?} current {:?} has_game={} needs_build_for={:?}", st.game_version, st.game_newest, st.game_current, st.has_game, st.needs_build_for);
        println!("needs_install={} {}", st.needs_install, st.verdict);
    }

    /// What Update game files would copy to XI_DEVICE from FFXI_GAME, printed (copies nothing).
    #[test]
    #[ignore = "asks the device XI_DEVICE over devicectl"]
    fn live_sync_plan() {
        let id = std::env::var("XI_DEVICE").expect("XI_DEVICE");
        let game = std::path::PathBuf::from(std::env::var("FFXI_GAME").expect("FFXI_GAME"));
        let st = super::device_state(&id, &super::app_id(""));
        let phone = st.game_version.expect("the phone's version");
        let mac = crate::provider::game_installed(&game).unwrap();
        let files = crate::provider::game_changed_since(&game, &phone).unwrap();
        let there: Vec<_> = files.iter().filter(|(f, _)| game.join(f).is_file()).collect();
        let mb = there.iter().map(|(_, n)| n).sum::<u64>() as f64 / 1048576.0;
        println!("phone {phone} -> mac {mac}: {} files ({} on this Mac), {mb:.1} MB", files.len(), there.len());
        for (f, n) in there.iter().take(8) {
            println!("  {f} {n}");
        }
    }

    /// An account's addons onto XI_DEVICE's app (XI_BUNDLE), from the launcher data folder XI_DATA.
    #[test]
    #[ignore = "copies to the device XI_DEVICE"]
    fn live_sync_addons() {
        let dev = std::env::var("XI_DEVICE").expect("XI_DEVICE");
        let bundle = std::env::var("XI_BUNDLE").expect("XI_BUNDLE");
        let data = std::path::PathBuf::from(std::env::var("XI_DATA").expect("XI_DATA"));
        let account = std::env::var("XI_ACCOUNT").ok();
        let r = super::sync_addons(&dev, &bundle, &data, account.as_deref(), (1, 1), &mut |p| println!("{} {}", p.label, p.detail));
        println!("{r:?}");
        assert!(r.is_ok());
    }
}
