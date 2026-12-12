// An account provider (docs/provider.md) is linked in when XI_PROVIDER names its folder. Without
// one the launcher still builds, with LandSandBoat accounts only.
use std::path::PathBuf;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(provider)");
    println!("cargo:rerun-if-env-changed=XI_PROVIDER");
    if let Some(dir) = std::env::var_os("XI_PROVIDER").filter(|d| !d.is_empty()).map(PathBuf::from) {
        link_provider(&dir);
    }
    tauri_build::build();
}

fn link_provider(dir: &PathBuf) {
    let spec = std::fs::read_to_string(dir.join("provider.json"))
        .unwrap_or_else(|e| panic!("XI_PROVIDER: no provider.json in {}: {e}", dir.display()));
    let spec: serde_json::Value = serde_json::from_str(&spec).expect("XI_PROVIDER: provider.json is not JSON");
    let lib = spec["lib"].as_str().expect("provider.json: \"lib\" is missing");
    let target = std::env::var("TARGET").unwrap_or_default();
    let by_target = dir.join(&target);
    let folder = if by_target.join(lib).exists() { by_target } else { dir.clone() };
    let file = folder.join(lib);
    if !file.exists() {
        panic!("XI_PROVIDER: {} is not there", file.display());
    }
    let name = lib.trim_start_matches("lib").trim_end_matches(".a").trim_end_matches(".lib");
    println!("cargo:rerun-if-changed={}", file.display());
    println!("cargo:rustc-link-search=native={}", folder.display());
    println!("cargo:rustc-link-lib=static={name}");
    for l in spec["link"].as_array().into_iter().flatten().filter_map(|l| l.as_str()) {
        println!("cargo:rustc-link-lib={l}");
    }
    // The provider is a Rust static library, so it carries its own copy of std, the same build as
    // the launcher's. The GNU and MSVC linkers refuse the second copy; this tells them to keep one.
    if target.contains("linux-gnu") {
        println!("cargo:rustc-link-arg=-Wl,--allow-multiple-definition");
    } else if target.contains("windows-msvc") {
        println!("cargo:rustc-link-arg=/FORCE:MULTIPLE");
    }
    println!("cargo:rustc-cfg=provider");
}
