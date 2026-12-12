//! iOS: the game made on the phone. The app carries xi-on-anything's kit and translator, never game
//! code (xi-on-anything's tools/build_ios.py toolchain): the player's own FFXiMain.dll and FFXi.dll
//! are translated here (phone_kit.py, in the app's Python), compiled and linked (LLVM's clang and lld,
//! in the app's own process: iOS starts no program of an app's), signed with the player's development
//! certificate (iOS loads only signed code, of the app's own team) and loaded (ios_game.rs).
//!
//! In the data folder: game/ (the translation, objects and XIGame.dylib, with XIGame.id naming the
//! kit, the translation and the certificate it was made with) and signing/ (cert.p12 and its password).

use std::ffi::{c_char, c_int, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};

extern "C" {
    fn xi_cc(argc: c_int, argv: *const *const c_char, err: *mut c_char, n: usize) -> c_int;
    fn xi_ld(argc: c_int, argv: *const *const c_char, err: *mut c_char, n: usize) -> c_int;
    fn xi_sign(path: *const c_char, ident: *const c_char, p12: *const u8, size: usize, password: *const c_char, err: *mut c_char, n: usize) -> c_int;
    fn xi_sign_check(p12: *const u8, size: usize, password: *const c_char, team: *mut c_char, name: *mut c_char, err: *mut c_char, n: usize) -> c_int;
    fn xi_py_run(home: *const c_char, site: *const c_char, script: *const c_char, argc: c_int, argv: *const *const c_char, log: *const c_char) -> c_int;
}

/// The app's bundle: the folder its executable is in.
fn bundle() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default()
}

fn data(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_data_dir().map_err(|e| e.to_string())
}

pub fn work_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(data(app)?.join("game"))
}

fn signing_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(data(app)?.join("signing"))
}

/// Whether this build of the app runs in the simulator (no signature needed there).
fn simulator() -> bool {
    cfg!(target_abi = "sim") || std::env::var("SIMULATOR_DEVICE_NAME").is_ok()
}

fn cstrings(args: &[String]) -> Result<(Vec<CString>, Vec<*const c_char>), String> {
    let owned: Vec<CString> = args.iter().map(|a| CString::new(a.as_str()).map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
    let ptrs = owned.iter().map(|c| c.as_ptr()).collect();
    Ok((owned, ptrs))
}

fn tool(f: unsafe extern "C" fn(c_int, *const *const c_char, *mut c_char, usize) -> c_int, args: &[String]) -> Result<(), String> {
    let (_owned, ptrs) = cstrings(args)?;
    let mut err = vec![0u8; 16384];
    let rc = unsafe { f(ptrs.len() as c_int, ptrs.as_ptr(), err.as_mut_ptr() as *mut c_char, err.len()) };
    if rc == 0 {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&err[..err.iter().position(|&b| b == 0).unwrap_or(err.len())]).into_owned();
    Err(if text.trim().is_empty() { format!("failed ({rc})") } else { text })
}

/// The game builds this app can make the game for (the kit's recomp/meta/builds.json): each one's label
/// and FFXiMain.dll's SHA-256, oldest first.
pub fn playable_builds() -> Vec<(String, String)> {
    let Ok(bytes) = std::fs::read(bundle().join("xi/phone/recomp/meta/builds.json")) else { return Vec::new() };
    let Ok(meta) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return Vec::new() };
    let mut out: Vec<(String, String)> = meta["builds"]
        .as_object()
        .map(|b| b.iter().filter_map(|(label, v)| Some((label.clone(), v["FFXiMain.dll"]["sha256"].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    out.sort();
    out
}

/// Whether this app can make the game at all (it carries the kit; an app built without it plays only
/// a library a Mac made).
pub fn can_build() -> bool {
    bundle().join("xi/kit/kit.id").is_file()
}

// ---- the certificate ----

#[derive(serde::Serialize, Default)]
pub struct Signing {
    /// a certificate is set
    pub set: bool,
    /// its team (the app's own must be the same) and its name
    pub team: String,
    pub name: String,
    /// the app's own team, from its provisioning profile, when it has one
    pub app_team: String,
    /// the simulator, which needs none
    pub not_needed: bool,
    pub error: String,
}

fn check(p12: &[u8], password: &str) -> Result<(String, String), String> {
    let pass = CString::new(password).map_err(|e| e.to_string())?;
    let (mut team, mut name, mut err) = (vec![0u8; 16], vec![0u8; 128], vec![0u8; 512]);
    let rc = unsafe {
        xi_sign_check(p12.as_ptr(), p12.len(), pass.as_ptr(), team.as_mut_ptr() as *mut c_char, name.as_mut_ptr() as *mut c_char,
                      err.as_mut_ptr() as *mut c_char, err.len())
    };
    let s = |b: &[u8]| String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]).into_owned();
    if rc != 0 {
        return Err(s(&err));
    }
    Ok((s(&team), s(&name)))
}

/// The team in the app's own provisioning profile (embedded.mobileprovision, which Sideloadly and
/// Xcode put in the bundle): the certificate's must be the same.
fn app_team() -> String {
    let Ok(bytes) = std::fs::read(bundle().join("embedded.mobileprovision")) else { return String::new() };
    // the profile is a signed plist: the XML is in it as is
    let text = String::from_utf8_lossy(&bytes);
    let Some(at) = text.find("<key>TeamIdentifier</key>") else { return String::new() };
    let rest = &text[at..];
    let (Some(a), Some(b)) = (rest.find("<string>"), rest.find("</string>")) else { return String::new() };
    rest[a + 8..b].trim().to_string()
}

pub fn signing_status(app: &AppHandle) -> Signing {
    let mut s = Signing { app_team: app_team(), not_needed: simulator(), ..Default::default() };
    let Ok(dir) = signing_dir(app) else { return s };
    let (Ok(p12), Ok(pass)) = (std::fs::read(dir.join("cert.p12")), std::fs::read_to_string(dir.join("password"))) else { return s };
    match check(&p12, &pass) {
        Ok((team, name)) => {
            s.set = true;
            s.team = team;
            s.name = name;
        }
        Err(e) => s.error = e,
    }
    s
}

/// Keeps the certificate at `path` (a .p12) with its password, once it opens.
pub fn signing_import(app: &AppHandle, path: &str, password: &str) -> Result<Signing, String> {
    let p12 = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let (team, _) = check(&p12, password)?;
    let mine = app_team();
    if !mine.is_empty() && mine != team {
        return Err(format!(
            "That certificate is team {team}'s, and this app was installed by team {mine}'s: use the Apple Account you installed it with."
        ));
    }
    let dir = signing_dir(app)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("cert.p12"), &p12).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("password"), password).map_err(|e| e.to_string())?;
    Ok(signing_status(app))
}

pub fn signing_remove(app: &AppHandle) -> Result<(), String> {
    let dir = signing_dir(app)?;
    let _ = std::fs::remove_file(dir.join("cert.p12"));
    let _ = std::fs::remove_file(dir.join("password"));
    Ok(())
}

// ---- the build ----

#[derive(Clone, serde::Serialize)]
pub struct Progress {
    /// translate | compile | link | sign
    pub stage: String,
    pub detail: String,
    /// 0..1 when known
    pub fraction: Option<f32>,
}

fn emit(app: &AppHandle, stage: &str, detail: impl Into<String>, fraction: Option<f32>) {
    let _ = app.emit("game-build-progress", Progress { stage: stage.into(), detail: detail.into(), fraction });
}

/// The DLLs' sizes and dates (src.stamp, written after a translation): a changed install (the game
/// updated) translates again. Not their paths: iOS moves the app's folder when it is installed again.
fn install_stamp(game: &Path) -> String {
    ["FFXiMain.dll", "FFXi.dll"]
        .iter()
        .map(|n| {
            let p = game.join(n);
            let m = std::fs::metadata(&p).ok();
            let size = m.as_ref().map(|m| m.len()).unwrap_or(0);
            let ms = m.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis()).unwrap_or(0);
            format!("{n} {size} {ms}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn read_trim(p: &Path) -> String {
    std::fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// What the library is made from: the kit, the translation, and the certificate's team.
fn ident(work: &Path, team: &str) -> String {
    format!("{} {} {team}", read_trim(&bundle().join("xi/kit/kit.id")), read_trim(&work.join("src.id"))).trim().to_string()
}

/// The game library for the install at `game`, made now unless the one there is this kit's, this
/// install's and this certificate's. Progress goes out as game-build-progress.
pub fn ensure(app: &AppHandle, game: &str) -> Result<PathBuf, String> {
    let game = Path::new(game);
    if !game.join("FFXiMain.dll").is_file() {
        return Err("The account's game folder has no FFXiMain.dll in it.".into());
    }
    if !can_build() {
        return Err("This app can't make the game itself (built without the kit): add a game library made on a Mac.".into());
    }
    let work = work_dir(app)?;
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let mut sign = signing_status(app);
    // a test of the build on a device, its signature made elsewhere (XI_BUILD_UNSIGNED at launch): the
    // library is left unsigned as XIGame.new.dylib, and only one signed and put in its place loads
    let unsigned = std::env::var("XI_BUILD_UNSIGNED").is_ok();
    if unsigned {
        sign.not_needed = true;
    }
    if !sign.not_needed && !sign.set {
        return Err(if sign.error.is_empty() {
            "Add your signing certificate first (Settings > Game on this iPhone > Signing certificate): iOS runs only code signed by the Apple Account the app was installed with.".into()
        } else {
            format!("The signing certificate doesn't open: {}", sign.error)
        });
    }
    let lib = work.join("XIGame.dylib");
    let stamp = install_stamp(game);
    let fresh_src = read_trim(&work.join("src.stamp")) == stamp.trim() && work.join("src.id").is_file();
    if fresh_src && lib.is_file() && read_trim(&work.join("XIGame.id")) == ident(&work, &sign.team) {
        return Ok(lib);
    }
    let _awake = crate::Awake::new();
    let log = work.join("build.log");
    let _ = std::fs::write(&log, "");
    let kit = bundle().join("xi/kit");
    if !fresh_src {
        emit(app, "translate", "Translating your game's code", None);
        translate(game, &work, &log)?;
        std::fs::write(work.join("src.stamp"), &stamp).map_err(|e| e.to_string())?;
    }
    let objs = compile(app, &kit, &work)?;
    emit(app, "link", "Linking the game", None);
    let out = work.join("XIGame.new.dylib");
    link(&kit, &objs, &out)?;
    if !sign.not_needed {
        emit(app, "sign", "Signing the game", None);
        let dir = signing_dir(app)?;
        let p12 = std::fs::read(dir.join("cert.p12")).map_err(|e| e.to_string())?;
        let pass = CString::new(std::fs::read_to_string(dir.join("password")).unwrap_or_default()).map_err(|e| e.to_string())?;
        let path = CString::new(out.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let mut err = vec![0u8; 1024];
        let rc = unsafe {
            xi_sign(path.as_ptr(), c"com.rubymatrix.xigame".as_ptr(), p12.as_ptr(), p12.len(), pass.as_ptr(), err.as_mut_ptr() as *mut c_char, err.len())
        };
        if rc != 0 {
            return Err(format!("Signing failed: {}", String::from_utf8_lossy(&err[..err.iter().position(|&b| b == 0).unwrap_or(0)])));
        }
    }
    if unsigned && !simulator() {
        return Err(format!("Built {} unsigned (XI_BUILD_UNSIGNED): sign it and put it in place as XIGame.dylib.", out.display()));
    }
    std::fs::rename(&out, &lib).map_err(|e| e.to_string())?;
    std::fs::write(work.join("XIGame.id"), ident(&work, &sign.team)).map_err(|e| e.to_string())?;
    Ok(lib)
}

fn translate(game: &Path, work: &Path, log: &Path) -> Result<(), String> {
    let b = bundle();
    let home = CString::new(b.join("python").to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    let site = CString::new(b.join("pysite").to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    let script = CString::new(b.join("xi/phone/tools/phone_kit.py").to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    let logc = CString::new(log.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    // capstone's binding finds its library in the app's Frameworks
    std::env::set_var("LIBCAPSTONE_PATH", b.join("Frameworks"));
    let args = ["--game".to_string(), game.to_string_lossy().into_owned(), "--kit".into(), work.to_string_lossy().into_owned(), "--target".into(), "ios".into()];
    let (_owned, ptrs) = cstrings(&args)?;
    let rc = unsafe { xi_py_run(home.as_ptr(), site.as_ptr(), script.as_ptr(), ptrs.len() as c_int, ptrs.as_ptr(), logc.as_ptr()) };
    if rc != 0 {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        let tail: Vec<&str> = text.lines().rev().take(6).collect();
        return Err(format!("Translating the game failed: {}", tail.into_iter().rev().collect::<Vec<_>>().join("\n")));
    }
    Ok(())
}

fn subst(flag: &str, kit: &Path, work: &Path) -> String {
    flag.replace("@KIT@/gen", &work.join("gen").to_string_lossy())
        .replace("@KIT@/src", &work.join("src").to_string_lossy())
        .replace("@KIT@", &kit.to_string_lossy())
}

/// Every source compiled (the translation's, then the kit's build.h sources), on every core; the
/// objects, in link order. An object newer than its source and made with the same flags is kept.
fn compile(app: &AppHandle, kit: &Path, work: &Path) -> Result<Vec<PathBuf>, String> {
    let cflags: Vec<String> = std::fs::read_to_string(kit.join("cflags.txt")).map_err(|e| e.to_string())?.lines().filter(|l| !l.is_empty()).map(|l| subst(l, kit, work)).collect();
    let mut jobs: Vec<(PathBuf, Vec<String>, PathBuf)> = Vec::new();
    let objdir = work.join("obj");
    std::fs::create_dir_all(&objdir).map_err(|e| e.to_string())?;
    for part in ["all", "ffxi"] {
        let dir = work.join("src").join(part);
        let mut srcs: Vec<PathBuf> = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "c"))
            .collect();
        srcs.sort();
        for s in srcs {
            let mut flags = cflags.clone();
            flags.push(format!("-I{}", dir.display()));
            let obj = objdir.join(format!("{part}_{}.o", s.file_stem().unwrap().to_string_lossy()));
            jobs.push((s, flags, obj));
        }
    }
    let host: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(kit.join("host.json")).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    for h in host {
        let src = kit.join("tree").join(h["source"].as_str().unwrap_or_default());
        let flags: Vec<String> = h["flags"].as_array().map(|a| a.iter().filter_map(|f| f.as_str()).map(|f| subst(f, kit, work)).collect()).unwrap_or_default();
        let obj = objdir.join(format!("host_{}.o", h["source"].as_str().unwrap_or_default().replace('/', "_")));
        jobs.push((src, flags, obj));
    }
    let objs: Vec<PathBuf> = jobs.iter().map(|j| j.2.clone()).collect();
    // keep what is up to date: made from this kit and this translation (their ids) with the same flags.
    // Paths are left out: an app update moves the app's folder, and its kit.id says what changed
    let src_id = read_trim(&work.join("src.id")) + &read_trim(&kit.join("kit.id"));
    let (kit_s, work_s) = (kit.to_string_lossy().into_owned(), work.to_string_lossy().into_owned());
    let key_of = move |flags: &[String]| format!("{src_id}\n{}", flags.join("\n").replace(&work_s, "@WORK@").replace(&kit_s, "@KIT@"));
    let todo: Vec<(PathBuf, Vec<String>, PathBuf)> = jobs
        .into_iter()
        .filter(|(_, flags, obj)| !(obj.is_file() && std::fs::read_to_string(obj.with_extension("flags")).is_ok_and(|k| k == key_of(flags))))
        .collect();
    let total = todo.len();
    let next = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicUsize::new(0));
    let failed: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let todo = Arc::new(todo);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 6);
    emit(app, "compile", format!("Compiling the game (0 of {total})"), Some(0.0));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let (next, done, failed, todo) = (next.clone(), done.clone(), failed.clone(), todo.clone());
            let app = app.clone();
            let key_of = key_of.clone();
            // clang's deep recursion wants a big stack
            std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn_scoped(scope, move || loop {
                    if failed.lock().unwrap().is_some() {
                        return;
                    }
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some((src, flags, obj)) = todo.get(i) else { return };
                    let mut args = vec!["clang".to_string(), "-c".into()];
                    args.extend(flags.iter().cloned());
                    args.extend([src.to_string_lossy().into_owned(), "-o".into(), obj.to_string_lossy().into_owned()]);
                    match tool(xi_cc, &args) {
                        Ok(()) => {
                            let _ = std::fs::write(obj.with_extension("flags"), key_of(flags));
                            let n = done.fetch_add(1, Ordering::SeqCst) + 1;
                            emit(&app, "compile", format!("Compiling the game ({n} of {total})"), Some(n as f32 / total.max(1) as f32));
                        }
                        Err(e) => {
                            *failed.lock().unwrap() = Some(format!("{}: {e}", src.file_name().unwrap_or_default().to_string_lossy()));
                        }
                    }
                })
                .expect("compile thread");
        }
    });
    if let Some(e) = failed.lock().unwrap().take() {
        log_line(work, &format!("compile failed: {e}"));
        return Err(format!("Compiling the game failed: {e}"));
    }
    Ok(objs)
}

fn link(kit: &Path, objs: &[PathBuf], out: &Path) -> Result<(), String> {
    let l: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(kit.join("link.json")).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let s = |k: &str| l[k].as_str().unwrap_or_default().to_string();
    let platform = if l["simulator"].as_bool().unwrap_or(false) { "ios-simulator" } else { "ios" };
    let mut args: Vec<String> = vec![
        "ld64.lld".into(), "-dylib".into(), "-arch".into(), "arm64".into(), "-platform_version".into(), platform.into(), s("min"), s("sdk_version"),
        "-syslibroot".into(), kit.join("sdk").to_string_lossy().into_owned(), "-install_name".into(), "@rpath/XIGame.dylib".into(),
        "-o".into(), out.to_string_lossy().into_owned(), "-adhoc_codesign".into(),
    ];
    args.extend(objs.iter().map(|o| o.to_string_lossy().into_owned()));
    for a in l["force_load"].as_array().into_iter().flatten().filter_map(|a| a.as_str()) {
        args.extend(["-force_load".into(), kit.join("lib").join(a).to_string_lossy().into_owned()]);
    }
    for a in l["archives"].as_array().into_iter().flatten().filter_map(|a| a.as_str()) {
        args.push(kit.join("lib").join(a).to_string_lossy().into_owned());
    }
    // -lm is libSystem's on Apple's systems (the kit has no stub of its own for it)
    args.extend(l["flags"].as_array().into_iter().flatten().filter_map(|a| a.as_str()).filter(|f| *f != "-lm").map(String::from));
    args.extend(["-lSystem".into(), "-lobjc".into()]);
    tool(xi_ld, &args).map_err(|e| {
        if let Some(work) = out.parent() {
            log_line(work, &format!("link failed: {e}\n{}", args.join(" ")));
        }
        format!("Linking the game failed: {e}")
    })
}

/// A line for build.log (the translation's output is there too).
fn log_line(work: &Path, text: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(work.join("build.log")) {
        let _ = writeln!(f, "{text}");
    }
}
