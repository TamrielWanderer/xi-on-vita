//! The account provider linked in at build time (docs/provider.md). Without one, `call` fails and
//! no account kind but LandSandBoat's exists.

use serde_json::{json, Value};
use std::sync::OnceLock;
use tauri::AppHandle;

/// What the provider said about itself at start-up.
struct Loaded {
    manifest: Value,
}

static LOADED: OnceLock<Option<Loaded>> = OnceLock::new();

#[cfg(provider)]
mod ffi {
    use super::*;
    use std::ffi::{c_char, c_void, CStr, CString};

    #[repr(C)]
    pub struct XiHost {
        abi: u32,
        ctx: *mut c_void,
        emit: extern "C" fn(*mut c_void, *const c_char, *const c_char),
        secret_get: extern "C" fn(*mut c_void, *const c_char) -> *mut c_char,
        secret_set: extern "C" fn(*mut c_void, *const c_char, *const c_char) -> i32,
        secret_delete: extern "C" fn(*mut c_void, *const c_char),
        free_str: extern "C" fn(*mut c_char),
        confirm: extern "C" fn(*mut c_void, *const c_char, *const c_char) -> i32,
        config_dir: *const c_char,
        cache_dir: *const c_char,
        log_dir: *const c_char,
        resource_dir: *const c_char,
    }

    extern "C" {
        fn xi_provider_init(host: *const XiHost) -> i32;
        fn xi_provider_manifest() -> *const c_char;
        fn xi_provider_call(method: *const c_char, args: *const c_char) -> *mut c_char;
        fn xi_provider_free(s: *mut c_char);
        fn xi_provider_shutdown();
    }

    struct Ctx {
        app: AppHandle,
    }

    unsafe fn text(p: *const c_char) -> String {
        if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
    }

    extern "C" fn emit(ctx: *mut c_void, event: *const c_char, json: *const c_char) {
        use tauri::Emitter;
        let ctx = unsafe { &*(ctx as *const Ctx) };
        let (event, json) = unsafe { (text(event), text(json)) };
        let data = serde_json::from_str::<Value>(&json).unwrap_or(Value::Null);
        // the launcher's own: the status line and the update's progress bars
        match event.as_str() {
            "state" => {
                let _ = ctx.app.emit("game-state", data.clone());
            }
            "update-progress" => {
                #[cfg(target_os = "android")]
                crate::android_game::update_progress(&data);
                let _ = ctx.app.emit("update-progress", data.clone());
            }
            _ => {}
        }
        let _ = ctx.app.emit("provider-event", json!({ "event": event, "data": data }));
    }

    extern "C" fn secret_get(_: *mut c_void, key: *const c_char) -> *mut c_char {
        match crate::secret_get(&unsafe { text(key) }).and_then(|v| CString::new(v).ok()) {
            Some(v) => v.into_raw(),
            None => std::ptr::null_mut(),
        }
    }

    extern "C" fn secret_set(_: *mut c_void, key: *const c_char, value: *const c_char) -> i32 {
        let (key, value) = unsafe { (text(key), text(value)) };
        if crate::secret_set(&key, &value).is_ok() { 0 } else { -1 }
    }

    extern "C" fn secret_delete(_: *mut c_void, key: *const c_char) {
        let _ = crate::secret_delete(&unsafe { text(key) });
    }

    extern "C" fn free_str(s: *mut c_char) {
        if !s.is_null() {
            drop(unsafe { CString::from_raw(s) });
        }
    }

    extern "C" fn confirm(ctx: *mut c_void, title: *const c_char, message: *const c_char) -> i32 {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
        let ctx = unsafe { &*(ctx as *const Ctx) };
        let (title, message) = unsafe { (text(title), text(message)) };
        let yes = ctx
            .app
            .dialog()
            .message(message)
            .title(title)
            .kind(MessageDialogKind::Info)
            .buttons(MessageDialogButtons::YesNo)
            .blocking_show();
        yes as i32
    }

    pub fn init(app: &AppHandle, dirs: [String; 4]) -> Option<Value> {
        // the host and its strings live as long as the process: the provider keeps pointers to them
        let c = |s: String| CString::new(s).unwrap_or_default().into_raw() as *const c_char;
        let host = Box::leak(Box::new(XiHost {
            abi: 1,
            ctx: Box::into_raw(Box::new(Ctx { app: app.clone() })) as *mut c_void,
            emit,
            secret_get,
            secret_set,
            secret_delete,
            free_str,
            confirm,
            config_dir: c(dirs[0].clone()),
            cache_dir: c(dirs[1].clone()),
            log_dir: c(dirs[2].clone()),
            resource_dir: c(dirs[3].clone()),
        }));
        if unsafe { xi_provider_init(host) } != 0 {
            eprintln!("[launcher] the account provider did not start");
            return None;
        }
        serde_json::from_str(&unsafe { text(xi_provider_manifest()) }).ok()
    }

    pub fn call(method: &str, args: &Value) -> Result<Value, String> {
        let m = CString::new(method).map_err(|e| e.to_string())?;
        let a = CString::new(args.to_string()).map_err(|e| e.to_string())?;
        let out = unsafe { xi_provider_call(m.as_ptr(), a.as_ptr()) };
        if out.is_null() {
            return Err("the account provider gave no answer".into());
        }
        let s = unsafe { text(out) };
        unsafe { xi_provider_free(out) };
        let v: Value = serde_json::from_str(&s).map_err(|e| e.to_string())?;
        match v.get("err").and_then(Value::as_str) {
            Some(e) => Err(e.to_string()),
            None => Ok(v.get("ok").cloned().unwrap_or(Value::Null)),
        }
    }

    pub fn shutdown() {
        unsafe { xi_provider_shutdown() };
    }
}

#[cfg(not(provider))]
mod ffi {
    use super::*;

    pub fn init(_: &AppHandle, _: [String; 4]) -> Option<Value> {
        None
    }

    pub fn call(_: &str, _: &Value) -> Result<Value, String> {
        Err("This launcher has no account provider.".into())
    }

    pub fn shutdown() {}
}

/// Starts the provider, once, at app start. `dirs`: config, cache, log and resource folders.
pub fn start(app: &AppHandle, dirs: [String; 4]) {
    let loaded = ffi::init(app, dirs).map(|manifest| Loaded { manifest });
    let _ = LOADED.set(loaded);
}

pub fn stop() {
    if loaded().is_some() {
        ffi::shutdown();
    }
}

fn loaded() -> Option<&'static Loaded> {
    LOADED.get().and_then(|l| l.as_ref())
}

/// The provider's manifest, or null.
pub fn manifest() -> Value {
    loaded().map(|l| l.manifest.clone()).unwrap_or(Value::Null)
}

/// Whether the provider adds to LandSandBoat accounts too.
pub fn extends_lsb() -> bool {
    loaded()
        .and_then(|l| l.manifest.get("extends"))
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|k| k == "lsb"))
}

pub fn available() -> bool {
    loaded().is_some()
}

/// Calls a provider hook. Blocks: keep it off the window's thread.
pub fn call(method: &str, args: Value) -> Result<Value, String> {
    if loaded().is_none() {
        return Err("This launcher has no account provider.".into());
    }
    ffi::call(method, &args)
}

fn plain(path: &std::path::Path) -> String {
    crate::game::plain_path(&path.to_string_lossy())
}

/// The install's version as the provider reads it, if it can.
pub fn game_installed(game: &std::path::Path) -> Option<String> {
    call("game.installed", json!({ "game_path": plain(game) })).ok()?.as_str().map(str::to_string)
}

/// The newest version, and whether `installed` is it.
pub struct Newest {
    pub version: String,
    pub current: bool,
}

pub fn game_newest(installed: &str, server: &str) -> Result<Newest, String> {
    let v = call("game.newest", json!({ "installed": installed, "server": server }))?;
    Ok(Newest {
        version: v["version"].as_str().unwrap_or_default().to_string(),
        current: v["current"].as_bool().unwrap_or(false),
    })
}

/// Brings the install up to date. The provider emits `update-progress` while it works.
pub fn game_update(game: &std::path::Path, server: &str) -> Result<String, String> {
    let v = call("game.update", json!({ "game_path": plain(game), "server": server }))?;
    Ok(v["version"].as_str().unwrap_or_default().to_string())
}

/// The version held in a folder of version files (a phone's copy), if any.
pub fn game_version_file(dir: &std::path::Path) -> Option<String> {
    call("game.version_file", json!({ "dir": plain(dir) })).ok()?.as_str().map(str::to_string)
}

/// The files that changed after version `since`, with their sizes.
pub fn game_changed_since(game: &std::path::Path, since: &str) -> Result<Vec<(String, u64)>, String> {
    let v = call("game.changed_since", json!({ "game_path": plain(game), "since": since }))?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Some((f.get(0)?.as_str()?.to_string(), f.get(1)?.as_u64()?)))
        .collect())
}

/// The name of the file in a game folder that holds its version, as the manifest gives it.
pub fn version_file_name() -> String {
    loaded().and_then(|l| l.manifest["game_version_file"].as_str()).unwrap_or_default().to_string()
}

/// Folders the provider wants copied beside the game folder, by name.
pub fn companions() -> Vec<String> {
    loaded()
        .and_then(|l| l.manifest["companions"].as_array())
        .map(|a| a.iter().filter_map(|n| n.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// The window code the provider ships, served as provider://localhost/ui.js and ui.css (the page
/// allows no inline scripts).
pub fn serve(request: &tauri::http::Request<Vec<u8>>) -> tauri::http::Response<Vec<u8>> {
    let (key, mime) = match request.uri().path() {
        "/ui.js" => ("js", "text/javascript"),
        "/ui.css" => ("css", "text/css"),
        _ => ("", ""),
    };
    match loaded().and_then(|l| l.manifest["ui"][key].as_str()) {
        Some(text) if !key.is_empty() => tauri::http::Response::builder()
            .header("Content-Type", mime)
            .header("Cache-Control", "no-cache")
            .body(text.as_bytes().to_vec())
            .unwrap(),
        _ => tauri::http::Response::builder().status(404).body(Vec::new()).unwrap(),
    }
}
