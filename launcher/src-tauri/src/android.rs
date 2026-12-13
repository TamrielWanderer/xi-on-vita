//! The game on an Android phone or tablet, from this computer: phone.rs's iPhone page, for Android.
//!
//! As on iPhone, the app is built here from the same sources and game install as the desktop client
//! (its code is made from the player's own game files, so it is never shipped), then installed over
//! adb, with USB or wireless debugging. xi-on-anything's tools/build_android.py does the build and the
//! install (`install --device`); this module fetches the Android tools it needs, checks the rest,
//! runs it and reports how it goes.
//!
//! - The tools: Google's NDK, SDK platform, build tools, platform tools (adb) and CMake, pinned by
//!   their SHA-1 in Google's own repository index, and a Java 17 (the system's, else Adoptium's,
//!   pinned by SHA-256), unpacked into the data folder. Getting them accepts the Android SDK License.
//! - The signing key: one per player, made at the first build and kept in the data folder. Android
//!   installs an update only when it is signed with the same key as the app there; without it the app
//!   (and the 14 GB game in its files) has to be removed first. The page says to back it up.
//! - The app's files: the game and its companion folders go in its external files folder (adb push),
//!   or in a folder of the player's choosing on internal storage or an SD card (Game Location), which
//!   outlives the app: game-dir.txt in its files names it, and the app asks for All files access;
//!   import.json, with the passwords, into its private files through `run-as` (the app is a debug
//!   build), where host/signin.c reads it once and moves the passwords into the Android Keystore.

use crate::installer::{self, Progress};
use crate::phone::{self, Check, Device, DeviceState, Status};
use crate::provider;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const PACKAGE: &str = "com.rubymatrix.xionanything";
/// the app's external files (getExternalFilesDir): the game folders go there
const FILES: &str = "/sdcard/Android/data/com.rubymatrix.xionanything/files";
const GAME: &str = "FINAL FANTASY XI";
/// the folder a Game Location puts the game in, on the storage chosen
const LOCATION_FOLDER: &str = "XI on Anything";
/// in the app's files: the folder holding the game when it isn't there (MainActivity.chosenGameDir)
const GAME_DIR_NOTE: &str = "game-dir.txt";
pub const LICENSE_URL: &str = "https://developer.android.com/studio/terms";
const KEY_ALIAS: &str = "xi";

/* --- the Android tools ------------------------------------------------------------------------------- */

/// One package of Google's SDK repository (https://dl.google.com/android/repository/repository2-3.xml):
/// where it goes in the SDK, and its archive for each host (file name, SHA-1, bytes).
struct SdkPackage {
    path: &'static str,
    mac: (&'static str, &'static str, u64),
    linux: (&'static str, &'static str, u64),
    windows: (&'static str, &'static str, u64),
}

const SDK_BASE: &str = "https://dl.google.com/android/repository/";
const NDK_VERSION: &str = "27.0.12077973";

const PACKAGES: [SdkPackage; 5] = [
    SdkPackage {
        path: "platform-tools",
        mac: ("platform-tools_r37.0.1-darwin.zip", "6ae73f4de6452dc57e62ec02b68eed92a4c21661", 16110554),
        linux: ("platform-tools_r37.0.1-linux.zip", "477254aa5f903c15cf51001717bdf347fb6b53e0", 9054187),
        windows: ("platform-tools_r37.0.1-win.zip", "e03e78b1d80b396f1c3358e31251cb31740e1110", 8044989),
    },
    SdkPackage {
        path: "platforms/android-36",
        mac: ("platform-36_r02.zip", "2c1a80dd4d9f7d0e6dd336ec603d9b5c55a6f576", 65878410),
        linux: ("platform-36_r02.zip", "2c1a80dd4d9f7d0e6dd336ec603d9b5c55a6f576", 65878410),
        windows: ("platform-36_r02.zip", "2c1a80dd4d9f7d0e6dd336ec603d9b5c55a6f576", 65878410),
    },
    SdkPackage {
        path: "build-tools/36.0.0",
        mac: ("build-tools_r36_macosx.zip", "199ae0047ee61e842f8ee0c6d3918e44fb9a1f83", 79121749),
        linux: ("build-tools_r36_linux.zip", "b0b6376977657e8ad9b969bacf4093601da2c6fb", 63737259),
        windows: ("build-tools_r36_windows.zip", "f16ccffd34de8790dede813a6c7d8e2c11a27b50", 58699878),
    },
    SdkPackage {
        path: "cmake/3.22.1",
        mac: ("cmake-3.22.1-darwin.zip", "8604eeef9adadb626dbb70a7ff58a87e6a7b967a", 38223266),
        linux: ("cmake-3.22.1-linux.zip", "fd0a48b4a758310df8c7aa51f59840ed48fe7ed8", 22308647),
        windows: ("cmake-3.22.1-windows.zip", "292778f32a7d5183e1c49c7897b870653f2d2c1b", 16116742),
    },
    SdkPackage {
        path: "ndk/27.0.12077973",
        mac: ("android-ndk-r27-darwin.zip", "1a4a8c39c018430ff170657fc1673d895f5e4570", 836135405),
        linux: ("android-ndk-r27-linux.zip", "5e5cd517bdb98d7e0faf2c494a3041291e71bdcc", 663957918),
        windows: ("android-ndk-r27-windows.zip", "0ea2756e6815356831bda3af358cce4cdb6a981e", 781482169),
    },
];

impl SdkPackage {
    fn archive(&self) -> (&'static str, &'static str, u64) {
        if cfg!(target_os = "macos") {
            self.mac
        } else if cfg!(windows) {
            self.windows
        } else {
            self.linux
        }
    }
}

/// Adoptium's Temurin 17 for this machine: (url, SHA-256, bytes), when there is one.
fn jdk_archive() -> Option<(&'static str, &'static str, u64)> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => (
            "https://github.com/adoptium/temurin17-binaries/releases/download/jdk-17.0.21%2B9/OpenJDK17U-jdk_aarch64_mac_hotspot_17.0.21_9.tar.gz",
            "78b08c7f5a0598242d5719c022e19479cb4a3aa45c37c19726a757a469ed1c15",
            186192554,
        ),
        ("macos", "x86_64") => (
            "https://github.com/adoptium/temurin17-binaries/releases/download/jdk-17.0.21%2B9/OpenJDK17U-jdk_x64_mac_hotspot_17.0.21_9.tar.gz",
            "868f5c672b3389fdbe48e44f94ae170f01668b1401360944fc7159d7cc9772cc",
            180879475,
        ),
        ("linux", "x86_64") => (
            "https://github.com/adoptium/temurin17-binaries/releases/download/jdk-17.0.21%2B9/OpenJDK17U-jdk_x64_linux_hotspot_17.0.21_9.tar.gz",
            "8b9b611d917e3dfd8419d3566b5949226f69b052fed7e109c1368add1dfe8711",
            193594705,
        ),
        ("linux", "aarch64") => (
            "https://github.com/adoptium/temurin17-binaries/releases/download/jdk-17.0.21%2B9/OpenJDK17U-jdk_aarch64_linux_hotspot_17.0.21_9.tar.gz",
            "3e4eca7ead088f080af1476007decf010a240a1eb4e1e78c54fa32fbcc347084",
            192336814,
        ),
        ("windows", "x86_64") => (
            "https://github.com/adoptium/temurin17-binaries/releases/download/jdk-17.0.21%2B9/OpenJDK17U-jdk_x64_windows_hotspot_17.0.21_9.zip",
            "98518ecf554465057ee5509462631deeee374bc368c12a411d225cd29381f84b",
            191117380,
        ),
        _ => return None,
    })
}

/// The launcher's data folder (installer::data_root): ~/Library/Application Support/xi-on-anything
/// on macOS, ~/.local/share/xi-on-anything on Linux, %LOCALAPPDATA%\xi-on-anything on Windows.
fn data_root() -> PathBuf {
    installer::data_root().unwrap_or_else(|| PathBuf::from(installer::DATA_DIR))
}

/// Where the fetched tools go: android/sdk (ANDROID_HOME) and android/jdk.
fn tools_root() -> PathBuf {
    data_root().join("android")
}

/// The SDK: the fetched one, else ANDROID_HOME's when it has every package.
fn sdk() -> PathBuf {
    let own = tools_root().join("sdk");
    if let Some(home) = std::env::var_os("ANDROID_HOME").filter(|h| !h.is_empty()).map(PathBuf::from) {
        if !has_all(&own) && has_all(&home) {
            return home;
        }
    }
    own
}

const STAMP: &str = ".xi-package";

fn has_package(sdk: &Path, p: &SdkPackage) -> bool {
    let dir = sdk.join(p.path);
    // ours say which archive they came from; another SDK's (Android Studio's) has its package.xml
    std::fs::read_to_string(dir.join(STAMP)).is_ok_and(|s| s.trim() == p.archive().1) || dir.join("package.xml").is_file()
}

fn has_all(sdk: &Path) -> bool {
    PACKAGES.iter().all(|p| has_package(sdk, p))
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// adb: the SDK's, else one on PATH.
fn adb_path() -> PathBuf {
    let own = sdk().join("platform-tools").join(exe("adb"));
    if own.is_file() { own } else { PathBuf::from("adb") }
}

fn adb(serial: Option<&str>) -> Command {
    let mut cmd = Command::new(adb_path());
    if let Some(s) = serial {
        cmd.args(["-s", s]);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    cmd
}

/// stdout of an adb command that worked
fn adb_out(serial: Option<&str>, args: &[&str]) -> Option<String> {
    let o = adb(serial).args(args).stdin(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// A JAVA_HOME with javac and keytool of Java 17 or later: JAVA_HOME's, macOS's java_home, else the
/// one fetched here.
fn java_home() -> Option<PathBuf> {
    let ok = |home: &Path| {
        let javac = home.join("bin").join(exe("javac"));
        if !javac.is_file() || !home.join("bin").join(exe("keytool")).is_file() {
            return false;
        }
        let out = Command::new(&javac).arg("-version").output().ok();
        let said = out.map(|o| String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned()).unwrap_or_default();
        // "javac 17.0.6", "javac 21"
        said.split_whitespace().nth(1).and_then(|v| v.split('.').next()?.parse::<u32>().ok()).is_some_and(|major| major >= 17)
    };
    let mut candidates: Vec<PathBuf> = vec![tools_root().join("jdk")];
    if let Some(h) = std::env::var_os("JAVA_HOME").filter(|h| !h.is_empty()) {
        candidates.push(PathBuf::from(h));
    }
    if cfg!(target_os = "macos") {
        if let Ok(o) = Command::new("/usr/libexec/java_home").args(["-v", "17+"]).output() {
            if o.status.success() {
                candidates.push(PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()));
            }
        }
    }
    candidates.into_iter().find(|h| ok(h))
}

/// What is still to fetch, and about how many MB it is.
fn missing() -> (Vec<&'static SdkPackage>, bool, u64) {
    let sdk = sdk();
    let pkgs: Vec<&SdkPackage> = PACKAGES.iter().filter(|p| !has_package(&sdk, p)).collect();
    let jdk = java_home().is_none();
    let bytes = pkgs.iter().map(|p| p.archive().2).sum::<u64>() + if jdk { jdk_archive().map_or(0, |j| j.2) } else { 0 };
    (pkgs, jdk, bytes / 1_000_000)
}

/// url into dest, checked against its SHA-1 (Google's index gives no other), reporting as it comes.
fn fetch_sha1(url: &str, dest: &Path, sha1: &str, on: &mut dyn FnMut(Option<f32>, String)) -> Result<(), String> {
    use sha1::{Digest, Sha1};
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(20))).build().into();
    let mut r = agent.get(url).call().map_err(|e| format!("{url}: {e}"))?;
    let total: Option<u64> = r.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse().ok());
    let tmp = dest.with_extension("part");
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    let mut body = r.body_mut().as_reader();
    let mut hash = Sha1::new();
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
    let have = hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    if have != sha1 {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{url}: the download is not what it should be (SHA-1 {have})"));
    }
    std::fs::rename(&tmp, dest).map_err(|e| e.to_string())
}

/// A zip into `into`, with its files' Unix modes (the NDK's compilers are executables) and symbolic
/// links. Every path stays inside `into`.
fn unzip(archive: &Path, into: &Path, on: &mut dyn FnMut(f32)) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("{}: {e}", archive.display()))?;
    let n = z.len();
    for i in 0..n {
        let mut e = z.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = e.enclosed_name() else { continue };
        let dst = into.join(rel);
        if e.is_dir() {
            std::fs::create_dir_all(&dst).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mode = e.unix_mode();
        #[cfg(unix)]
        if mode.is_some_and(|m| m & 0o170000 == 0o120000) {
            let mut target = String::new();
            e.read_to_string(&mut target).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(&dst);
            std::os::unix::fs::symlink(&target, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
            continue;
        }
        let mut out = std::fs::File::create(&dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        std::io::copy(&mut e, &mut out).map_err(|e| format!("{}: {e}", dst.display()))?;
        #[cfg(unix)]
        if let Some(m) = mode {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(m & 0o777));
        }
        #[cfg(not(unix))]
        let _ = mode;
        if i % 500 == 0 {
            on(i as f32 / n as f32);
        }
    }
    Ok(())
}

/// What an archive unpacked into `dir` is: its one folder at the top (most of Google's zips, and
/// Java's), else `dir` itself (CMake's has bin/ and share/ at its top).
fn package_root(dir: &Path) -> Result<PathBuf, String> {
    let entries: Vec<PathBuf> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
    match entries.as_slice() {
        [one] if one.is_dir() => Ok(one.clone()),
        [] => Err(format!("{}: the archive was empty", dir.display())),
        _ => Ok(dir.to_path_buf()),
    }
}

/// Fetches whatever of the Android tools is missing (the player asked, and accepted the license).
pub fn get_tools(report: &mut dyn FnMut(Progress)) -> Result<String, String> {
    let (pkgs, jdk, mb) = missing();
    if pkgs.is_empty() && !jdk {
        return Ok("The Android tools are all here.".into());
    }
    let steps = pkgs.len() as u32 + jdk as u32;
    let sdk = tools_root().join("sdk");
    let downloads = tools_root().join("downloads");
    let mut step = 0;
    for p in pkgs {
        step += 1;
        let (file, sha1, bytes) = p.archive();
        let label = format!("Getting {} ({} MB)", p.path, bytes / 1_000_000);
        report(Progress { step, steps, label: label.clone(), ..Default::default() });
        let zip = downloads.join(file);
        fetch_sha1(&format!("{SDK_BASE}{file}"), &zip, sha1, &mut |fraction, detail| {
            report(Progress { step, steps, label: label.clone(), fraction, detail })
        })?;
        let unpack = tools_root().join("unpacking");
        let _ = std::fs::remove_dir_all(&unpack);
        std::fs::create_dir_all(&unpack).map_err(|e| e.to_string())?;
        let label = format!("Unpacking {}", p.path);
        unzip(&zip, &unpack, &mut |f| report(Progress { step, steps, label: label.clone(), fraction: Some(f), ..Default::default() }))?;
        let top = package_root(&unpack)?;
        std::fs::write(top.join(STAMP), sha1).map_err(|e| e.to_string())?;
        let dest = sdk.join(p.path);
        std::fs::create_dir_all(dest.parent().unwrap()).map_err(|e| e.to_string())?;
        installer::replace_dir(&top, &dest)?;
        let _ = std::fs::remove_dir_all(&unpack);
        let _ = std::fs::remove_file(&zip);
    }
    if jdk {
        step += 1;
        let (url, sha256, bytes) = jdk_archive().ok_or("No Java 17 download for this machine: install a JDK 17 and set JAVA_HOME.")?;
        let label = format!("Getting Java 17 ({} MB)", bytes / 1_000_000);
        report(Progress { step, steps, label: label.clone(), ..Default::default() });
        let archive = downloads.join(if url.ends_with(".zip") { "jdk.zip" } else { "jdk.tar.gz" });
        installer::download(url, &archive, Some(sha256), &mut |fraction, detail| {
            report(Progress { step, steps, label: label.clone(), fraction, detail })
        })?;
        report(Progress { step, steps, label: "Unpacking Java 17".into(), ..Default::default() });
        let unpack = tools_root().join("unpacking");
        let _ = std::fs::remove_dir_all(&unpack);
        std::fs::create_dir_all(&unpack).map_err(|e| e.to_string())?;
        if url.ends_with(".zip") {
            unzip(&archive, &unpack, &mut |_| {})?;
        } else {
            installer::unpack_tar_gz(&archive, &unpack, 0)?;
        }
        let top = package_root(&unpack)?;
        // macOS's is a bundle: jdk-17.0.21+9/Contents/Home
        let home = if top.join("Contents/Home").is_dir() { top.join("Contents/Home") } else { top.clone() };
        installer::replace_dir(&home, &tools_root().join("jdk"))?;
        let _ = std::fs::remove_dir_all(&unpack);
        let _ = std::fs::remove_file(&archive);
    }
    let _ = std::fs::remove_dir(&downloads);
    Ok(format!("The Android tools are here (about {mb} MB fetched), in {}.", tools_root().display()))
}

/* --- the player's signing key ------------------------------------------------------------------------ */

/// The folder that holds the key and its password: the one thing to back up.
pub fn key_dir() -> PathBuf {
    data_root().join("Android signing key")
}

fn key_files() -> (PathBuf, PathBuf) {
    let d = key_dir();
    (d.join("xi-on-anything.p12"), d.join("password.txt"))
}

/// The key and its password, made the first time (keytool, RSA 4096, good for 100 years).
fn ensure_key(java: &Path) -> Result<(PathBuf, String), String> {
    let (key, pass_file) = key_files();
    if key.is_file() {
        let pass = std::fs::read_to_string(&pass_file).map_err(|e| format!("{}: {e} (restore the whole folder from your backup)", pass_file.display()))?;
        return Ok((key, pass.trim().to_string()));
    }
    std::fs::create_dir_all(key_dir()).map_err(|e| e.to_string())?;
    let mut bytes = [0u8; 24];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).map_err(|_| "no random numbers")?;
    let pass: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&pass_file).and_then(|mut f| f.write_all(pass.as_bytes())).map_err(|e| e.to_string())?;
    }
    let readme = "This is the key your XI on Anything app for Android is signed with. Keep a copy of this \
folder somewhere safe (another drive, your cloud storage).\n\nAndroid installs an update of an app only when it \
is signed with the same key. Without this folder, the next build can't update the app on your phone: it would \
have to be removed first, and its game files (about 14 GB) with it.\n\nOn a new computer, put this folder back \
in the launcher's data folder before building.\n";
    let _ = std::fs::write(key_dir().join("README.txt"), readme);
    let o = Command::new(java.join("bin").join(exe("keytool")))
        .args(["-genkeypair", "-keystore"])
        .arg(&key)
        .args(["-storetype", "PKCS12", "-alias", KEY_ALIAS, "-keyalg", "RSA", "-keysize", "4096", "-validity", "36500"])
        .args(["-dname", "CN=XI on Anything player"])
        .args(["-storepass:env", "XI_KEY_PASS", "-keypass:env", "XI_KEY_PASS"])
        .env("XI_KEY_PASS", &pass)
        .output()
        .map_err(|e| e.to_string())?;
    if !o.status.success() {
        let _ = std::fs::remove_file(&key);
        return Err(format!("Making the signing key failed: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok((key, pass))
}

/// Shows the key's folder in the file manager.
pub fn reveal_key() -> Result<(), String> {
    let d = key_dir();
    if !d.is_dir() {
        return Err("There is no key yet: it is made at the first build.".into());
    }
    let mut cmd = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        Command::new("explorer")
    } else {
        installer::system("xdg-open")
    };
    cmd.arg(&d).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/* --- devices ----------------------------------------------------------------------------------------- */

/// The Android devices adb sees: ready ones `connected`; one waiting for "Allow USB debugging" or
/// offline is listed, not connected, and says so in its model.
pub fn devices() -> Result<Vec<Device>, String> {
    let out = adb_out(None, &["devices", "-l"]).ok_or("adb didn't answer (get the Android tools first).")?;
    Ok(out
        .lines()
        .skip_while(|l| !l.starts_with("List of devices"))
        .skip(1)
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let id = words.next()?.to_string();
            let state = words.next()?.to_string();
            let field = |k: &str| l.split_whitespace().find_map(|w| w.strip_prefix(k)).map(|v| v.replace('_', " "));
            let model = field("model:").unwrap_or_default();
            let what = match state.as_str() {
                "device" => model.clone(),
                "unauthorized" => "waiting for you to allow USB debugging on it".into(),
                "offline" => "offline: unlock it, or plug it in again".into(),
                s => s.to_string(),
            };
            Some(Device {
                name: if model.is_empty() { id.clone() } else { model },
                id,
                model: what,
                os: String::new(),
                connected: state == "device",
                developer_mode: None,
            })
        })
        .collect())
}

fn getprop(serial: &str, prop: &str) -> String {
    adb_out(Some(serial), &["shell", "getprop", prop]).unwrap_or_default().trim().to_string()
}

/// The Python the desktop client's install made (with capstone and pefile), and what it needs set.
fn python(src: &installer::Source) -> (PathBuf, Vec<(&'static str, PathBuf)>) {
    if cfg!(windows) {
        let tools = installer::toolchain_dir().unwrap_or_default();
        return (
            tools.join("python").join("python.exe"),
            vec![("LLVM_MINGW", tools.join("llvm-mingw")), ("XI_HOST_CC", tools.join("llvm-mingw").join("bin").join("clang.exe"))],
        );
    }
    let own = src.dir.join(".venv/bin/python3");
    if own.exists() {
        return (own, Vec::new());
    }
    let desktop = installer::source().dir.join(".venv/bin/python3");
    if desktop.exists() || cfg!(target_os = "macos") {
        return (desktop, Vec::new());
    }
    // Linux: the system's python3 with the wheels installer.rs unpacked
    let site = installer::linux_root().unwrap_or_default().join("tools").join("python");
    (installer::python3().unwrap_or_else(|_| PathBuf::from("python3")), vec![("PYTHONPATH", site)])
}

/// What an Android build needs, in the order to fix it.
pub fn status() -> Status {
    let mut checks = Vec::new();
    let src = phone::source();

    let (pkgs, jdk, mb) = missing();
    let tools_ok = pkgs.is_empty() && !jdk;
    checks.push(Check {
        key: "tools",
        ok: tools_ok,
        title: "The Android build tools".into(),
        detail: if tools_ok {
            format!("Android NDK {NDK_VERSION}, SDK 36, Java 17: {}", sdk().display())
        } else {
            let mut what: Vec<&str> = pkgs.iter().map(|p| p.path.split('/').next().unwrap_or(p.path)).collect();
            if jdk {
                what.push("Java 17");
            }
            format!(
                "Missing: {}. About {mb} MB from Google and Adoptium, kept in {}. Getting them accepts the Android SDK License Agreement (Open).",
                what.join(", "),
                tools_root().display()
            )
        },
        link: (!tools_ok).then(|| LICENSE_URL.into()),
        action: (!tools_ok).then_some(("android_get_tools", "Get them")),
    });

    // LuaJIT's build runs two small programs of its own on this computer
    let compiler = if cfg!(target_os = "macos") {
        Command::new("xcode-select").arg("-p").output().is_ok_and(|o| o.status.success())
    } else if cfg!(windows) {
        installer::toolchain_dir().is_some_and(|t| t.join("llvm-mingw").is_dir())
    } else {
        Command::new("cc").arg("--version").output().is_ok_and(|o| o.status.success())
    };
    checks.push(Check {
        key: "compiler",
        ok: compiler,
        title: "A C compiler on this computer".into(),
        detail: if compiler {
            "Found".into()
        } else if cfg!(target_os = "macos") {
            "Run xcode-select --install in Terminal (Apple's command line tools).".into()
        } else if cfg!(windows) {
            "Install the client for one of your accounts first: its build tools have one.".into()
        } else {
            "Install your system's C compiler (gcc or clang, as the package build-essential or base-devel).".into()
        },
        link: None,
        action: None,
    });

    let (py, env) = python(&src);
    let python_ok = Command::new(&py).envs(env.iter().map(|(k, v)| (*k, v))).args(["-c", "import capstone, pefile"]).output().is_ok_and(|o| o.status.success());
    let game_build = phone::prepared_build(&src);
    let prepared = python_ok && game_build.is_some();
    checks.push(Check {
        key: "client",
        ok: prepared,
        title: "The game client on this computer".into(),
        detail: match &game_build {
            Some(b) if python_ok => format!("Prepared for the game build {b}, from {}", src.dir.display()),
            _ => "Install the client for one of your accounts first (Accounts > Edit > Client > Install): the \
                  phone's app is built from the same files."
                .into(),
        },
        link: None,
        action: None,
    });

    let mut devices = if tools_ok || adb_path().is_file() { devices().unwrap_or_default() } else { Vec::new() };
    for d in devices.iter_mut().filter(|d| d.connected) {
        d.os = getprop(&d.id, "ro.build.version.release");
    }
    let ready_device = devices.iter().find(|d| d.connected);
    let unauthorized = devices.iter().any(|d| d.model.starts_with("waiting for you"));
    checks.push(Check {
        key: "device",
        ok: ready_device.is_some(),
        title: "Your Android phone or tablet".into(),
        detail: if ready_device.is_some() {
            "Connected".into()
        } else if unauthorized {
            "On the phone, tap Allow on \"Allow USB debugging?\" (tick Always allow from this computer). No prompt? \
             Unplug it and plug it in again, unlocked."
                .into()
        } else if !tools_ok {
            "Get the Android tools first: adb, which talks to the phone, is one of them.".into()
        } else {
            "Once, on the phone: Settings > About phone, tap Build number seven times (Developer options). Then in \
             Settings > System > Developer options, turn on USB debugging and connect it with a cable; or turn on \
             Wireless debugging (Android 11 or later) and pair it below."
                .into()
        },
        link: None,
        action: None,
    });

    // what the app needs of the device: ARM64, Android 10 (API 29), Vulkan
    let fit = ready_device.map(|d| {
        let abi = getprop(&d.id, "ro.product.cpu.abilist");
        let api: u32 = getprop(&d.id, "ro.build.version.sdk").parse().unwrap_or(0);
        let vulkan = adb_out(Some(&d.id), &["shell", "pm", "list", "features"]).is_some_and(|f| f.contains("android.hardware.vulkan.level"));
        (abi.split(',').any(|a| a == "arm64-v8a"), api, vulkan)
    });
    checks.push(Check {
        key: "device_fit",
        ok: matches!(fit, Some((true, api, true)) if api >= 29),
        title: "What the app needs of it".into(),
        detail: match fit {
            None => "An ARM64 phone or tablet with Android 10 or later and Vulkan: most made since 2019.".into(),
            Some((false, ..)) => "This device isn't ARM64 (arm64-v8a), which the app is built for.".into(),
            Some((_, api, _)) if api < 29 => format!("It has Android API {api}; the app needs Android 10 (API 29) or later."),
            Some((_, _, false)) => "It doesn't offer Vulkan, which the app draws with.".into(),
            Some(_) => "ARM64, Android 10 or later, Vulkan".into(),
        },
        link: None,
        action: None,
    });

    let (key, _) = key_files();
    checks.push(Check {
        key: "signing",
        ok: true,
        title: "Your signing key".into(),
        detail: if key.is_file() {
            format!(
                "{}: back this folder up. An update installs only when it is signed with this key; without it the app (and its game files) would have to be removed first.",
                key_dir().display()
            )
        } else {
            format!("Made at the first build, in {}. Back that folder up then.", key_dir().display())
        },
        link: None,
        action: key.is_file().then_some(("android_reveal_key", "Show")),
    });

    // never an app without the provider's sign-in when there is one: installed over one with it, the
    // player loses it (phone.rs provider_build)
    let built = phone::provider_build(&src);
    checks.push(Check {
        key: "provider",
        ok: built.ok,
        title: "The account provider's client".into(),
        detail: built.detail.clone(),
        link: None,
        action: None,
    });
    let ready = checks.iter().all(|c| c.ok);
    Status { checks, devices, ready, provider: provider::available() && built.ok, game_build, bundle_ids: Vec::new() }
}

/// Pairs with a phone's Wireless debugging ("Pair device with pairing code": its address and code),
/// or, without a code, connects to its address (the one on the Wireless debugging screen).
pub fn pair(address: &str, code: &str) -> Result<String, String> {
    let address = address.trim();
    if address.is_empty() || address.starts_with('-') || address.contains(char::is_whitespace) {
        return Err("Type the address the phone shows (192.168.1.20:37155, say).".into());
    }
    let code = code.trim();
    let (args, what): (Vec<&str>, &str) = if code.is_empty() { (vec!["connect", address], "Connected") } else { (vec!["pair", address, code], "Paired") };
    let o = adb(None).args(&args).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let said = String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).trim().to_string();
    // adb connect answers 0 for "failed to connect" too
    if !o.status.success() || said.contains("failed") || said.contains("unable") || said.contains("error") {
        return Err(if said.is_empty() { "adb couldn't reach it.".into() } else { said });
    }
    Ok(if code.is_empty() {
        format!("{what} to {address}.")
    } else {
        format!("{what} with {address}. The phone shows up by itself in a few seconds; if not, type the address on its Wireless debugging screen (without a code) and Pair again.")
    })
}

/* --- what is on a device ----------------------------------------------------------------------------- */

/// A shell command for adb, its paths quoted for the phone's shell.
fn quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

/// A file of the device's, None when it isn't there.
fn read_file(serial: &str, path: &str) -> Option<Vec<u8>> {
    let o = adb(Some(serial)).args(["exec-out", &format!("cat {} 2>/dev/null", quote(path))]).stdin(Stdio::null()).output().ok()?;
    (o.status.success() && !o.stdout.is_empty()).then_some(o.stdout)
}

/// The app installed on the device: (versionName, versionCode), None when it isn't.
fn installed(serial: &str) -> Option<(String, String)> {
    let out = adb_out(Some(serial), &["shell", "dumpsys", "package", PACKAGE])?;
    let field = |k: &str| out.split_whitespace().find_map(|w| w.strip_prefix(k)).map(str::to_string);
    let code = field("versionCode=")?;
    Some((field("versionName=").unwrap_or_default(), code))
}

/// The folder the game's folders are in on the device: its Game Location (game-dir.txt), else the app's
/// files.
fn chosen_dir(serial: &str) -> Option<String> {
    let note = read_file(serial, &format!("{FILES}/{GAME_DIR_NOTE}"))?;
    let dir = String::from_utf8_lossy(&note).lines().next()?.trim().to_string();
    (!dir.is_empty()).then_some(dir)
}

fn game_root(serial: &str) -> String {
    chosen_dir(serial).unwrap_or_else(|| FILES.to_string())
}

/// A storage the game can go on (Game Location): its name for the page and its folder for the game,
/// "" for the app's own files.
#[derive(serde::Serialize, Clone, Debug, PartialEq)]
pub struct Storage {
    pub label: String,
    pub path: String,
}

/// The device's storages: the app's own files, the internal (shared) storage and each SD card or USB
/// drive mounted under /storage.
pub fn storages(serial: &str) -> Vec<Storage> {
    let listing = adb_out(Some(serial), &["shell", "ls /storage"]).unwrap_or_default();
    storages_of(&listing)
}

fn storages_of(listing: &str) -> Vec<Storage> {
    let mut v = vec![
        Storage { label: "The app's own folder (removed with the app)".into(), path: String::new() },
        Storage { label: "Internal storage".into(), path: format!("/storage/emulated/0/{LOCATION_FOLDER}") },
    ];
    for name in listing.split_whitespace().filter(|n| *n != "emulated" && *n != "self") {
        v.push(Storage { label: format!("SD card ({name})"), path: format!("/storage/{name}/{LOCATION_FOLDER}") });
    }
    v
}

fn read_patch_ver(serial: &str) -> Option<String> {
    let name = provider::version_file_name();
    if name.is_empty() {
        return None;
    }
    let bytes = read_file(serial, &format!("{}/{GAME}/{name}", game_root(serial)))?;
    let tmp = std::env::temp_dir().join(format!("xi-android-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).ok()?;
    let v = std::fs::write(tmp.join(&name), bytes).ok().and_then(|_| provider::game_version_file(&tmp));
    let _ = std::fs::remove_dir_all(&tmp);
    v
}

/// What is on the device, against what this computer would build, and what to do about it.
pub fn device_state(serial: &str) -> DeviceState {
    let (build_version, build_build) = phone::would_build(&phone::source());
    let mut st = DeviceState { build_version, build_build, ..Default::default() };
    if let Some((name, code)) = installed(serial) {
        st.app_version = Some(name);
        st.app_build = Some(code);
    }
    if st.app_version.is_some() {
        st.game_dir = chosen_dir(serial);
        let root = game_root(serial);
        if read_file(serial, &format!("{root}/{GAME}/{}", provider::version_file_name())).is_some() {
            st.has_game = true;
            st.game_version = read_patch_ver(serial);
        }
        st.needs_build_for = read_file(serial, &format!("{root}/{GAME}/needs-build.json"))
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v["version"].as_str().map(str::to_string));
    }
    phone::judge(&mut st, "this computer");
    st
}

/* --- build, install, copy, update, send -------------------------------------------------------------- */

/// What Android said, in words: the reasons an install fails that the player can do something about.
fn explain_install(e: &str) -> String {
    if e.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") || e.contains("signatures do not match") {
        format!(
            "The XI on Anything on the phone was signed with another key (a build from another computer, or before \
             this one's key), so Android won't update it. Put back the key folder you backed up ({}), or remove the \
             app on the phone (its game files go with it) and Build and install again.",
            key_dir().display()
        )
    } else if e.contains("INSTALL_FAILED_USER_RESTRICTED") {
        "The phone refused the install: allow it on the phone when it asks, or turn on Install via USB in \
         Developer options (some phones ask for that), then try again."
            .into()
    } else if e.contains("INSTALL_FAILED_INSUFFICIENT_STORAGE") {
        "The phone hasn't room for the app: free some space and try again.".into()
    } else {
        e.to_string()
    }
}

/// Builds the app, signs it with the player's key and installs it on the device `serial` as an update.
pub fn build_and_install(serial: &str, addons: Option<(&Path, Option<&str>)>, report: &mut dyn FnMut(Progress)) -> Result<String, String> {
    const STEPS: u32 = 5;
    // the sources first: a check below may only pass with newer ones (the provider's client)
    let src = phone::source();
    installer::git(&src, report, 1, STEPS)?;
    let st = status();
    if let Some(c) = st.checks.iter().find(|c| !c.ok) {
        return Err(format!("{}: {}", c.title, c.detail));
    }
    let built = phone::provider_build(&src);
    if !built.ok {
        return Err(format!("The account provider's client: {}", built.detail));
    }
    let name = st.devices.iter().find(|d| d.id == serial).map(|d| d.name.clone()).unwrap_or_else(|| serial.to_string());
    let java = java_home().ok_or("No Java 17 here: get the Android tools.")?;
    let (key, pass) = ensure_key(&java)?;

    let sdk = sdk();
    let ndk = sdk.join("ndk").join(NDK_VERSION);
    let cmake_bin = sdk.join("cmake/3.22.1/bin");
    let mut path = vec![cmake_bin, java.join("bin")];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    let (py, env) = python(&src);
    let mut cmd = Command::new(&py);
    cmd.current_dir(&src.dir)
        .arg("-u")
        .arg("tools/build_android.py")
        .args(["install", "--device", serial, "--key-alias", KEY_ALIAS, "--keystore"])
        .arg(&key)
        .env("ANDROID_HOME", &sdk)
        .env("ANDROID_NDK_HOME", &ndk)
        .env("JAVA_HOME", &java)
        .env("PATH", std::env::join_paths(path).map_err(|e| e.to_string())?)
        .env("XI_ANDROID_KEYSTORE_PASS", &pass)
        .env("PYTHONUTF8", "1")
        .envs(env.iter().map(|(k, v)| (*k, v)));
    cmd.envs(built.env);
    let mut cur = Progress { step: 2, steps: STEPS, label: "Building the app".into(), ..Default::default() };
    report(cur.clone());
    installer::run_streamed(cmd, &mut |line| {
        let t = line.trim();
        // "<group>: compiling n files (...)" as a group starts; "> <command>" for each step it runs
        if let Some((group, _)) = t.split_once(": compiling ") {
            cur.fraction = None;
            cur.detail = format!("Compiling {group}");
            report(cur.clone());
        } else if let Some(c) = t.strip_prefix("> ") {
            if c.contains("android_deps.py") {
                cur.label = "Building SDL and the shader compiler for Android (once)".into();
            } else if c.contains("build_android_apk.py") {
                cur = Progress { step: 3, steps: STEPS, label: "Packaging and signing the app".into(), ..Default::default() };
            } else if c.contains(" install -r") {
                cur = Progress { step: 4, steps: STEPS, label: format!("Installing on {name}"), ..Default::default() };
            } else if c.contains("make") && c.contains("luajit") {
                cur.label = "Building LuaJIT for Android".into();
            }
            cur.detail = c.chars().take(120).collect();
            report(cur.clone());
        }
    })
    .map_err(|e| format!("Building for {name} failed: {}", explain_install(&e)))?;
    // the account's addons, so the game there loads what it does here
    let with = match addons {
        Some((data, account)) => format!(" with {}", sync_addons(serial, data, account, (5, STEPS), report)?),
        None => String::new(),
    };
    Ok(format!(
        "Installed on {name}{with}, {}for the game build {}, signed with your key (back up {}). Open XI on Anything there to play.",
        if provider::available() { "with the provider's sign-in, " } else { "" },
        st.game_build.as_deref().unwrap_or("here"),
        key_dir().display()
    ))
}

fn dir_bytes(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_bytes(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// The KB under `path` on the device (du), for a copy's progress.
fn remote_kb(serial: &str, path: &str) -> u64 {
    adb_out(Some(serial), &["shell", &format!("du -sk {} 2>/dev/null", quote(path))])
        .and_then(|o| o.split_whitespace().next()?.parse().ok())
        .unwrap_or(0)
}

/// adb push `from` into the device's folder `to` (made first), reporting from what is there so far.
fn push_tracked(serial: &str, from: &Path, to: &str, base_kb: u64, total_kb: u64, on: &mut dyn FnMut(Option<f32>, String)) -> Result<(), String> {
    let mut child = adb(Some(serial)).arg("push").arg(from).arg(format!("{to}/")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let mut err = child.stderr.take().unwrap();
    let errs = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let parent_kb = || remote_kb(serial, to);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            let errs = errs.join().unwrap_or_default();
            if !status.success() {
                return Err(errs.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("adb push failed").to_string());
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(2));
        let kb = parent_kb().saturating_sub(base_kb).min(total_kb);
        on((total_kb > 0).then(|| kb as f32 / total_kb as f32), format!("{:.1} of {:.1} GB", kb as f64 / 1048576.0, total_kb as f64 / 1048576.0));
    }
}

/// Copies the install at `game` onto the device as "FINAL FANTASY XI", and the provider's companion folders
/// beside it, when there are any: into `location` (a Storage's folder) and the app told where (game-dir.txt),
/// else into the app's files. About 14 GB: it takes a while.
pub fn copy_game(serial: &str, game: &Path, location: Option<&str>, report: &mut dyn FnMut(Progress)) -> Result<String, String> {
    let location = location.map(str::trim).filter(|l| !l.is_empty());
    let root = location.unwrap_or(FILES).to_string();
    let mut folders = vec![(game.to_path_buf(), GAME)];
    for name in provider::companions() {
        if let Some(extra) = game.parent().map(|p| p.join(&name)).filter(|v| v.is_dir()) {
            folders.push((extra, Box::leak(name.into_boxed_str()) as &str));
        }
    }
    let steps = folders.len() as u32;
    // room for it
    let need: u64 = folders.iter().map(|(f, _)| dir_bytes(f)).sum::<u64>() / 1024;
    // the storage it goes on: its volume's room (an SD card's own), from the folder's nearest part that exists
    let volume = if root.starts_with("/storage/") && !root.starts_with("/storage/emulated/") {
        root.splitn(4, '/').take(3).collect::<Vec<_>>().join("/")
    } else {
        "/sdcard".to_string()
    };
    let free_kb: Option<u64> = adb_out(Some(serial), &["shell", &format!("df -k {}", quote(&volume))]).and_then(|o| {
        let line = o.lines().last()?;
        line.split_whitespace().nth(3)?.parse().ok()
    });
    if let Some(free) = free_kb {
        if free < need {
            return Err(format!(
                "The phone has {:.1} GB free; the game needs {:.1} GB. Free some space and try again.",
                free as f64 / 1048576.0,
                need as f64 / 1048576.0
            ));
        }
    }
    for (i, (folder, as_name)) in folders.iter().enumerate() {
        let step = i as u32 + 1;
        let label = format!("Copying {as_name} to the phone");
        report(Progress { step, steps, label: label.clone(), detail: "Keep the phone connected; this can take a while.".into(), ..Default::default() });
        let to = format!("{root}/{as_name}");
        let o = adb(Some(serial)).args(["shell", &format!("mkdir -p {}", quote(&to))]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(format!("The phone didn't make the folder for {as_name}: {}", String::from_utf8_lossy(&o.stderr).trim()));
        }
        let total_kb = dir_bytes(folder) / 1024;
        let base_kb = remote_kb(serial, &to);
        // each thing at the folder's top goes into the folder there, whatever the folder is called here
        let entries: Vec<PathBuf> = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?.flatten().map(|e| e.path()).collect();
        for e in entries {
            push_tracked(serial, &e, &to, base_kb, total_kb, &mut |fraction, detail| {
                report(Progress { step, steps, label: label.clone(), fraction, detail })
            })
            .map_err(|err| format!("Copying {} failed: {err}", e.display()))?;
        }
    }
    // where the app finds them: game-dir.txt in its files for a Game Location, none for its own files
    let note = format!("{FILES}/{GAME_DIR_NOTE}");
    let script = match location {
        Some(dir) => format!("mkdir -p {} && printf '%s\\n' {} > {}", quote(FILES), quote(dir), quote(&note)),
        None => format!("rm -f {}", quote(&note)),
    };
    let o = adb(Some(serial)).args(["shell", &script]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err(format!("The game is on the phone, but the app couldn't be told where: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(match location {
        Some(dir) => format!("The game's files are on the phone, in {dir}. The app asks for All files access the first time it opens, to read them there."),
        None => "The game's files are on the phone.".into(),
    })
}

/// Brings the game's files on the device up to this computer's, copying only what changed
/// (phone::sync_with).
pub fn sync_game(serial: &str, game: &Path, report: &mut dyn FnMut(Progress)) -> Result<String, String> {
    phone::sync_with(|| read_patch_ver(serial), &mut |from, file| push_game_file(serial, from, file), game, "this computer", report)
}

/// One file of the install (`file`: its path in the game folder) over the device's copy of it.
fn push_game_file(serial: &str, from: &Path, file: &str) -> Result<(), String> {
    let to = format!("{}/{GAME}/{file}", game_root(serial));
    let o = adb(Some(serial)).arg("push").arg(from).arg(&to).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("adb push failed").to_string())
    }
}

/// Runs `sh -c script` as the app (run-as, in its private files' parent), with `input` on stdin; the
/// output, or why it failed.
fn run_as(serial: &str, script: &str, input: &[u8]) -> Result<String, String> {
    let mut child = adb(Some(serial))
        .args(["shell", &format!("run-as {PACKAGE} sh -c {}", quote(script))])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input).map_err(|e| e.to_string())?;
    }
    let o = child.wait_with_output().map_err(|e| e.to_string())?;
    let said = String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).trim().to_string();
    if o.status.success() {
        Ok(said)
    } else {
        Err(said.lines().last().unwrap_or("run-as failed").to_string())
    }
}

/// Copies an account's enabled addons (addons::for_phone) into the app's private files, where host64
/// reads its data, with the account's addons.cfg: one tar through run-as. An addon's settings go
/// over only where the phone has none yet. A one-line summary.
pub fn sync_addons(serial: &str, data: &Path, account: Option<&str>, step: (u32, u32), report: &mut dyn FnMut(Progress)) -> Result<String, String> {
    let set = crate::addons::for_phone(data, account)?;
    report(Progress { step: step.0, steps: step.1, label: "Copying the addons".into(), ..Default::default() });
    let mut items = set.folders.clone();
    if !set.settings.is_empty() {
        // which settings folders the phone lacks: one line each of the missing
        let check = set.settings.iter().map(|r| format!("[ -e files/{0} ] || echo {0}", quote(r))).collect::<Vec<_>>().join("; ");
        let missing = run_as(serial, &check, b"")?;
        items.extend(missing.lines().map(str::trim).filter(|l| set.settings.iter().any(|s| s == l)).map(str::to_string));
    }
    if !items.is_empty() {
        let tar = Command::new("tar").arg("-C").arg(data).arg("-cf").arg("-").args(&items).output().map_err(|e| format!("tar: {e}"))?;
        if !tar.status.success() {
            return Err(format!("Packing the addons failed: {}", String::from_utf8_lossy(&tar.stderr).trim()));
        }
        run_as(serial, "mkdir -p files && cd files && tar -xf -", &tar.stdout).map_err(|e| format!("Copying the addons failed: {e}"))?;
    }
    // the account's list of what loads, last: the game reads it at its next start
    run_as(serial, "mkdir -p files && cat > files/addons.cfg.part && mv files/addons.cfg.part files/addons.cfg", &set.cfg)
        .map_err(|e| format!("Copying addons.cfg failed: {e}"))?;
    Ok(if set.names.is_empty() { "no addons on".into() } else { format!("addons {}", set.names.join(", ")) })
}

/// Puts an account (its IDs and passwords, as JSON for host/signin.c's import_account) in the app's
/// private files on the device, through run-as and adb shell's stdin: it never touches the phone's shared
/// storage, nor a file on this computer. The app reads it once at its next start, moves the passwords
/// into the Android Keystore and removes it.
pub fn send_account(serial: &str, account: &serde_json::Value) -> Result<(), String> {
    let text = account.to_string();
    let mut child = adb(Some(serial))
        // adb shell passes stdin through (shell protocol v2, Android 7 and later) and answers
        .args(["shell", &format!("run-as {PACKAGE} sh -c 'umask 077; mkdir -p files && cat > files/import.json.part && mv files/import.json.part files/import.json && echo sent'")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    let o = child.wait_with_output().map_err(|e| e.to_string())?;
    let said = String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).trim().to_string();
    if o.status.success() && said.ends_with("sent") {
        return Ok(());
    }
    Err(if said.contains("not debuggable") || said.contains("Unknown package") || said.contains("is unknown") {
        "The phone didn't take it: Build and install the app there first (this computer reaches only its own builds).".into()
    } else {
        format!("The phone didn't take it: {}", said.lines().last().unwrap_or("run-as failed"))
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn storages_are_the_apps_internal_and_each_card() {
        let v = super::storages_of("emulated\nself\n1A2B-3C4D\n");
        let paths: Vec<&str> = v.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, ["", "/storage/emulated/0/XI on Anything", "/storage/1A2B-3C4D/XI on Anything"]);
        assert_eq!(v[2].label, "SD card (1A2B-3C4D)");
        assert_eq!(super::storages_of("").len(), 2); // no card, or ls failed
    }

    #[test]
    fn quoting_survives_quotes() {
        assert_eq!(super::quote("/a/FINAL FANTASY XI/it's"), "'/a/FINAL FANTASY XI/it'\\''s'");
    }

    #[test]
    fn every_package_has_an_archive_here() {
        for p in &super::PACKAGES {
            let (file, sha1, bytes) = p.archive();
            assert!(file.ends_with(".zip") && sha1.len() == 40 && bytes > 0, "{}", p.path);
        }
    }

    /// What this computer has for an Android build, printed.
    #[test]
    #[ignore = "asks adb and the tools on this computer"]
    fn live_status() {
        let st = super::status();
        for c in &st.checks {
            println!("{} {:<36} {}", if c.ok { "ok " } else { "-- " }, c.title, c.detail);
        }
        for d in &st.devices {
            println!("device {} {} {} Android {} connected={}", d.id, d.name, d.model, d.os, d.connected);
        }
        println!("ready={} provider={} build={:?}", st.ready, st.provider, st.game_build);
    }

    /// Fetches the Android tools still missing, as the page's Get them does, printing the steps.
    #[test]
    #[ignore = "downloads about a gigabyte from Google"]
    fn live_get_tools() {
        let mut last = String::new();
        let r = super::get_tools(&mut |p| {
            let line = format!("{}/{} {}", p.step, p.steps, p.label);
            if line != last {
                println!("{line}");
                last = line;
            }
        });
        println!("{r:?}");
        assert!(r.is_ok());
    }

    /// Build and install on XI_DEVICE, as the page's button does, printing the steps.
    #[test]
    #[ignore = "builds the app and installs it on the device XI_DEVICE"]
    fn live_install() {
        let id = std::env::var("XI_DEVICE").expect("XI_DEVICE");
        let mut last = String::new();
        let r = super::build_and_install(&id, None, &mut |p| {
            let line = format!("{}/{} {} | {}", p.step, p.steps, p.label, p.detail);
            if line != last {
                println!("{line}");
                last = line;
            }
        });
        println!("{r:?}");
        assert!(r.is_ok());
    }

    /// Copy game files from FFXI_GAME to XI_DEVICE, printing the steps.
    #[test]
    #[ignore = "copies the game (about 14 GB) to the device XI_DEVICE"]
    fn live_copy_game() {
        let id = std::env::var("XI_DEVICE").expect("XI_DEVICE");
        let game = std::path::PathBuf::from(std::env::var("FFXI_GAME").expect("FFXI_GAME"));
        let mut last = String::new();
        let r = super::copy_game(&id, &game, None, &mut |p| {
            let line = format!("{}/{} {} {:?}", p.step, p.steps, p.label, p.fraction.map(|f| (f * 10.0) as i32));
            if line != last {
                println!("{line} {}", p.detail);
                last = line;
            }
        });
        println!("{r:?}");
        assert!(r.is_ok());
    }

    /// Update game files from FFXI_GAME to XI_DEVICE, printing the steps.
    #[test]
    #[ignore = "copies changed game files to the device XI_DEVICE"]
    fn live_sync_game() {
        let id = std::env::var("XI_DEVICE").expect("XI_DEVICE");
        let game = std::path::PathBuf::from(std::env::var("FFXI_GAME").expect("FFXI_GAME"));
        let r = super::sync_game(&id, &game, &mut |p| println!("{}/{} {} {}", p.step, p.steps, p.label, p.detail));
        println!("{r:?}");
        assert!(r.is_ok());
    }

    /// What Update game files copies for a device at XI_SINCE (an older version), pushed to XI_DEVICE
    /// with sync_game's own push, then read back: without updating this computer's game.
    #[test]
    #[ignore = "copies changed game files to the device XI_DEVICE"]
    fn live_push_changed_files() {
        let id = std::env::var("XI_DEVICE").expect("XI_DEVICE");
        let game = std::path::PathBuf::from(std::env::var("FFXI_GAME").expect("FFXI_GAME"));
        let since = std::env::var("XI_SINCE").expect("XI_SINCE");
        let files: Vec<_> = crate::provider::game_changed_since(&game, &since).unwrap().into_iter().filter(|(f, _)| game.join(f).is_file()).collect();
        let mb = files.iter().map(|(_, n)| n).sum::<u64>() as f64 / 1048576.0;
        println!("{} files since {since}, {mb:.1} MB", files.len());
        for (f, _) in &files {
            super::push_game_file(&id, &game.join(f), f).unwrap();
        }
        assert_eq!(super::read_patch_ver(&id), crate::provider::game_installed(&game));
        println!("phone now {:?}", super::read_patch_ver(&id));
    }

    /// Sends a made-up LandSandBoat account (XI_TEST_USER, XI_TEST_PASS, XI_TEST_SERVER) to XI_DEVICE.
    #[test]
    #[ignore = "puts a test account in the app on the device XI_DEVICE"]
    fn live_send_test_account() {
        let id = std::env::var("XI_DEVICE").expect("XI_DEVICE");
        let account = serde_json::json!({
            "format": "xi-signin-import/1",
            "method": "lsb",
            "user": std::env::var("XI_TEST_USER").expect("XI_TEST_USER"),
            "sqex_id": "",
            "server": std::env::var("XI_TEST_SERVER").unwrap_or_else(|_| "127.0.0.1".into()),
            "password": std::env::var("XI_TEST_PASS").expect("XI_TEST_PASS"),
            "sqex_password": "",
            "otp_required": false,
        });
        let r = super::send_account(&id, &account);
        println!("{r:?}");
        assert!(r.is_ok());
    }

    /// What is on the device XI_DEVICE (its adb serial), printed.
    #[test]
    #[ignore = "asks the device XI_DEVICE over adb"]
    fn live_device_state() {
        let id = std::env::var("XI_DEVICE").expect("XI_DEVICE");
        let st = super::device_state(&id);
        println!("app {:?} {:?} / build {:?} {:?}", st.app_version, st.app_build, st.build_version, st.build_build);
        println!("game {:?} newest {:?} current {:?} has_game={} needs_build_for={:?}", st.game_version, st.game_newest, st.game_current, st.has_game, st.needs_build_for);
        println!("needs_install={} {}", st.needs_install, st.verdict);
    }
}
