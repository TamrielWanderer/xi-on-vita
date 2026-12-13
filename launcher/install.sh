#!/bin/bash
# Build and install the XI on Anything launcher on this Mac from its sources: for those with access to
# this (private) repository. Players install a release instead, with the public repository's
# installer (ff-on-anything/xi-on-anything's install.sh; tools/release.sh publishes there):
#
#   curl -fsSL https://raw.githubusercontent.com/ff-on-anything/xi-on-anything/main/install.sh | bash
#
# This one, from a checkout: ./install.sh. Run it again to update: it fetches the newest sources
# and rebuilds.
#
# An app built on this Mac is not quarantined, so it opens without the Gatekeeper warning a
# downloaded app gets when it is not signed and notarized with an Apple Developer ID.
#
# What it does, as xi-on-anything's tools/install-source.sh does for the game:
#   - Xcode's command line tools when they are missing (clang, git: a dialog from Apple, click Install)
#   - Rust, from rustup.rs, when there is no cargo (into ~/.cargo and ~/.rustup, as rustup always does)
#   - Tauri's command line tool, the first time, into the launcher's own folder (a few minutes)
#   - the sources in ~/Library/Application Support/XI on Mac/source, then "XI on Anything.app" into
#     /Applications (~/Applications when /Applications is not writable), and opens it
#
# XI_LAUNCHER_REPO (git URL), XI_LAUNCHER_BRANCH (default main), XI_LAUNCHER_SOURCE (folder) and
# XI_LAUNCHER_APPS (where the app goes) override the defaults; XI_LAUNCHER_NO_OPEN=1 does not open it.

# Everything is inside main, so a download cut short runs nothing.
main() {
    set -e
    local repo="${XI_LAUNCHER_REPO:-https://github.com/ff-on-anything/xi-on-anything-launcher.git}"
    local branch="${XI_LAUNCHER_BRANCH:-main}"
    local base="$HOME/Library/Application Support/XI on Mac"
    local src="${XI_LAUNCHER_SOURCE:-$base/source}"
    local tools="$base/tools"
    local app_name="XI on Anything.app"
    local old_name="XI on Mac.app"

    if [ "$(uname -s)" != "Darwin" ]; then
        echo "This installer is for macOS." >&2
        exit 1
    fi
    if [ "$(uname -m)" != "arm64" ]; then
        echo "XI on Anything needs Apple silicon (M1 or later)." >&2
        exit 1
    fi

    if ! xcode-select -p >/dev/null 2>&1 || ! xcrun --find clang >/dev/null 2>&1; then
        echo "First, this Mac needs Apple's command line tools (free, about 1 GB)."
        echo "A dialog opens: click Install. This carries on when they are in."
        xcode-select --install >/dev/null 2>&1 || true
        until xcode-select -p >/dev/null 2>&1 && xcrun --find clang >/dev/null 2>&1; do
            sleep 5
        done
        echo "Command line tools installed."
    fi

    # Rust: the one already here, else rustup's (stable, the minimal profile)
    [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
    if ! command -v cargo >/dev/null 2>&1; then
        echo "Installing Rust (rustup.rs, about 500 MB)…"
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
        . "$HOME/.cargo/env"
    fi
    if command -v rustup >/dev/null 2>&1; then
        rustup toolchain list | grep -q '^stable' || rustup toolchain install stable --profile minimal
    fi

    # Tauri's command line tool, which bundles the .app: kept in the launcher's folder
    mkdir -p "$tools"
    if [ ! -x "$tools/bin/cargo-tauri" ]; then
        echo "Building Tauri's command line tool (once; a few minutes)…"
        cargo install tauri-cli --version "^2" --locked --root "$tools"
    fi
    export PATH="$tools/bin:$PATH"

    if [ -d "$src/.git" ]; then
        echo "Updating the sources in $src"
        git -C "$src" fetch --depth 1 origin "$branch"
        git -C "$src" checkout -q -B "$branch" FETCH_HEAD
    else
        echo "Getting the sources into $src"
        mkdir -p "$(dirname "$src")"
        git clone --depth 1 --branch "$branch" "$repo" "$src"
    fi

    echo "Building ${app_name}…"
    (cd "$src/src-tauri" && cargo tauri build --bundles app)
    local built="$src/src-tauri/target/release/bundle/macos/$app_name"
    if [ ! -d "$built" ]; then
        echo "The build did not make $app_name." >&2
        exit 1
    fi

    local apps="${XI_LAUNCHER_APPS:-/Applications}"
    if [ -z "$XI_LAUNCHER_APPS" ] && [ ! -w "$apps" ]; then
        apps="$HOME/Applications"
    fi
    mkdir -p "$apps"
    # a running launcher is asked to quit before it is replaced
    if pgrep -f "$apps/($app_name|$old_name)/Contents/MacOS/" >/dev/null 2>&1; then
        echo "Quitting the running launcher…"
        osascript -e 'tell application id "com.rubymatrix.xi-launcher" to quit' >/dev/null 2>&1 || true
        sleep 2
    fi
    # the app was "XI on Mac.app" up to 0.4.2
    rm -rf "$apps/$app_name" "$apps/$old_name"
    ditto "$built" "$apps/$app_name"
    echo "Installed $apps/$app_name"

    if [ -z "$XI_LAUNCHER_NO_OPEN" ]; then
        open "$apps/$app_name"
    fi
}

main "$@"
