//! iOS: the game in this app's own process (one process an app). The game is xi-on-anything's host
//! and the player's own translated install as one library, XIGame.dylib, which this app never ships:
//! either the app makes it on the phone (ios_build.rs: the kit's compiler, translator and signature)
//! into its data folder, or a Mac made it (xi-on-anything's tools/build_ios.py kit) and Sideloadly
//! injected it. Play calls its xi_ios_play (platforms/ios/ios_main.c) on the main thread, where it runs
//! until the game ends, SDL pumping the run loop as it goes, and the launcher's view comes back after.

use std::ffi::{c_char, c_int, CString};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager};

type Play = unsafe extern "C" fn(c_int, *mut *mut c_char) -> c_int;

/// The game library the phone makes: <data>/game/XIGame.dylib.
pub fn built_library(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("game").join("XIGame.dylib"))
}

fn lookup(handle: *mut libc::c_void) -> Option<Play> {
    let p = unsafe { libc::dlsym(handle, c"xi_ios_play".as_ptr()) };
    (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut libc::c_void, Play>(p) })
}

/// Whether the game is already in the process: injected (Sideloadly), or loaded by an earlier Play.
pub fn loaded() -> bool {
    lookup(libc::RTLD_DEFAULT).is_some()
}

/// How many times the game has run in this process: the game keeps state of its own in its library's
/// globals (and threads) that a second run in the same library trips over, so each later run is a
/// fresh copy of the library (its own globals), loaded from a copy of the file.
static LAST: std::sync::Mutex<Option<Play>> = std::sync::Mutex::new(None);
static RUNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn open(path: &Path) -> Result<Play, String> {
    let c = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    let h = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if h.is_null() {
        let e = unsafe { std::ffi::CStr::from_ptr(libc::dlerror()) }.to_string_lossy().into_owned();
        return Err(format!("{}: {e}", path.display()));
    }
    lookup(h).ok_or_else(|| format!("{}: no xi_ios_play in it", path.display()))
}

/// The file the game's code came from (the library an earlier run loaded, or Sideloadly's).
fn library_of(play: Play) -> Option<PathBuf> {
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    if unsafe { libc::dladdr(play as *const libc::c_void, &mut info) } == 0 || info.dli_fname.is_null() {
        return None;
    }
    Some(PathBuf::from(unsafe { std::ffi::CStr::from_ptr(info.dli_fname) }.to_string_lossy().into_owned()))
}

/// The game's entry: in the process already, else the library at `path` (the phone's own build, or one
/// a Mac made, put in the app's Frameworks) loaded now; after a first run, a fresh copy of it.
fn play_fn(paths: &[PathBuf]) -> Result<Play, String> {
    let runs = RUNS.load(std::sync::atomic::Ordering::SeqCst);
    if runs > 0 {
        let first = lookup(libc::RTLD_DEFAULT)
            .or_else(|| LAST.lock().ok().and_then(|l| *l))
            .and_then(library_of)
            .or_else(|| paths.iter().find(|p| p.is_file()).cloned())
            .ok_or("The game library is gone.")?;
        let copy = std::env::temp_dir().join(format!("XIGame-{}-{runs}.dylib", std::process::id()));
        let _ = std::fs::remove_file(&copy);
        std::fs::copy(&first, &copy).map_err(|e| format!("{}: {e}", copy.display()))?;
        return open(&copy);
    }
    if let Some(p) = lookup(libc::RTLD_DEFAULT) {
        return Ok(p);
    }
    let mut why = String::new();
    for path in paths.iter().filter(|p| p.is_file()) {
        match open(path) {
            Ok(p) => {
                *LAST.lock().unwrap() = Some(p);
                return Ok(p);
            }
            Err(e) => why = e,
        }
    }
    Err(if why.is_empty() { "The game isn't built yet.".into() } else { format!("The game library didn't load ({why}).") })
}

/// Where a game library may be: the phone's own build, then one shipped in the app's Frameworks.
pub fn candidates(app: &AppHandle) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = built_library(app).into_iter().collect();
    if let Some(exe) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        v.push(exe.join("Frameworks").join("XIGame.dylib"));
    }
    v
}

/// Starts the game with `args` (after the app's own defaults) and `env` (its sign-in), returning at
/// once. A game library already here (in the process, the phone's own build, a Mac's in Frameworks)
/// plays; else the phone makes one first (ios_build.rs, minutes the first time, its progress as
/// game-build-progress). The game runs on the main thread; game-exited (its exit code) says when it
/// ended, and game-state an error before it started.
pub fn start(app: &AppHandle, game: &str, args: &[String], env: &[(String, String)]) -> Result<(), String> {
    // argv[0] the app's own path, and the base registry (the game's defaults, gamepad map included)
    // from the launcher's resources: the game looks beside argv[0], where the app has none
    let exe = std::env::current_exe().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|_| "XI on Anything".into());
    let mut all = vec![exe];
    let bundle = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let regs = [bundle.map(|b| b.join("assets").join("ffxi.reg")), app.path().resource_dir().ok().map(|r| r.join("ffxi.reg"))];
    if let Some(reg) = regs.into_iter().flatten().find(|r| r.is_file()) {
        all.extend(["--reg".to_string(), reg.to_string_lossy().into_owned()]);
    }
    all.extend(args.iter().cloned());
    let env = env.to_vec();
    let app2 = app.clone();
    let game = game.to_string();
    std::thread::spawn(move || {
        // a library made on a Mac (in the process, or in Frameworks) plays as it is; else the phone's own
        let mac = loaded() || candidates(&app2).iter().skip(1).any(|p| p.is_file());
        if !mac && RUNS.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            if let Err(e) = crate::ios_build::ensure(&app2, &game) {
                let _ = app2.emit("game-state", serde_json::json!({ "state": "error", "message": e }));
                return;
            }
        }
        let play = match play_fn(&candidates(&app2)) {
            Ok(p) => p,
            Err(e) => {
                let _ = app2.emit("game-state", serde_json::json!({ "state": "error", "message": e }));
                return;
            }
        };
        let _ = app2.emit("game-state", serde_json::json!({ "state": "playing", "message": "" }));
        let app3 = app2.clone();
        // on the main queue itself, not in tao's run_on_main_thread: the game runs for as long as it is
        // played, pumping the run loop, and tao panics at an event (a window losing focus) that comes
        // while one of its own callbacks is still running
        main_queue(move || {
            for (k, v) in &env {
                std::env::set_var(k, v);
            }
            let owned: Vec<CString> = all.iter().filter_map(|a| CString::new(a.as_str()).ok()).collect();
            let mut argv: Vec<*mut c_char> = owned.iter().map(|c| c.as_ptr() as *mut c_char).collect();
            argv.push(std::ptr::null_mut());
            RUNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let code = unsafe { play((argv.len() - 1) as c_int, argv.as_mut_ptr()) };
            // the sign-in goes with the game
            for (k, _) in &env {
                std::env::remove_var(k);
            }
            let _ = app3.emit("game-exited", code);
        });
    });
    Ok(())
}

/// `f` on the main thread, from GCD's main queue.
fn main_queue(f: impl FnOnce() + Send + 'static) {
    #[repr(C)]
    struct Queue([u8; 0]);
    extern "C" {
        static _dispatch_main_q: Queue;
        fn dispatch_async_f(queue: *const Queue, context: *mut std::ffi::c_void, work: extern "C" fn(*mut std::ffi::c_void));
    }
    extern "C" fn trampoline(ctx: *mut std::ffi::c_void) {
        let f = unsafe { Box::from_raw(ctx as *mut Box<dyn FnOnce() + Send>) };
        f();
    }
    let boxed: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(f));
    unsafe { dispatch_async_f(&_dispatch_main_q, Box::into_raw(boxed) as *mut std::ffi::c_void, trampoline) };
}
