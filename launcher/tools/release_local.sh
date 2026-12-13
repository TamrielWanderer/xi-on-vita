#!/bin/bash
# Release the launcher from this Mac, without GitHub Actions: what .github/workflows/release.yml does,
# run here. macOS is built natively, Windows cross-compiled (cargo-xwin, NSIS's makensis), and Linux
# in the Docker box of tools/linux. The files go to a draft release of the public repository
# (ff-on-anything/xi-on-anything), which is made public only once every file is in place, as the
# workflow does: installed launchers update from its latest.json.
#
#   tools/release_local.sh                    build every platform, upload, ask, then publish
#   tools/release_local.sh --only mac,win     build only those (linux, mac, win), upload, no publish
#   tools/release_local.sh --no-publish       build and upload to the draft, leave it a draft
#   tools/release_local.sh --publish-only     the draft's files are all there (a run that stopped
#                                             before publishing): latest.json, SHA256SUMS, publish
#   tools/release_local.sh --yes              publish without asking
#
# Needs: gh (signed in, with write access to the public repository), node (npx), rustup with the
# x86_64-pc-windows-msvc target, cargo-xwin, Homebrew's llvm and lld (clang-cl, llvm-rc, lld-link),
# Docker running (Linux builds in it; Windows' makensis is tools/nsis's, in it), and the updater's key:
#   TAURI_SIGNING_PRIVATE_KEY (the key, or the path of its file) and TAURI_SIGNING_PRIVATE_KEY_PASSWORD
# XI_PROVIDER names a built account provider (docs/provider.md) to link in. Without it the launcher
# has LandSandBoat accounts only.
#
# XI_LAUNCHER_PUBLIC overrides the public repository.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$PWD"

public="${XI_LAUNCHER_PUBLIC:-ff-on-anything/xi-on-anything}"
tauri_cli="@tauri-apps/cli@2"
only="linux,mac,win"
publish=ask
publish_only=0
while [ $# -gt 0 ]; do
    case "$1" in
        --only) only="$2"; publish=no; shift 2 ;;
        --no-publish) publish=no; shift ;;
        --publish-only) publish_only=1; shift ;;
        --yes) [ "$publish" = ask ] && publish=yes; shift ;;
        -h|--help) sed -n '2,24p' "$0"; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done
want() { case ",$only," in *",$1,"*) return 0 ;; *) return 1 ;; esac; }
say() { printf '\n== %s\n' "$*"; }
die() { echo "$*" >&2; exit 1; }

version="$(python3 -c 'import json; print(json.load(open("src-tauri/tauri.conf.json"))["version"])')"
tag="v$version"
cargo_version="$(sed -n 's/^version = "\(.*\)"/\1/p' src-tauri/Cargo.toml | head -1)"
[ "$cargo_version" = "$version" ] || die "tauri.conf.json says $version, Cargo.toml $cargo_version: make them the same."
command -v gh >/dev/null || die "gh is not installed."
gh api user --jq .login >/dev/null 2>&1 || die "gh is not signed in (gh auth login)."

draft="$(gh release view "$tag" --repo "$public" --json isDraft -q .isDraft 2>/dev/null || true)"
[ "$draft" = false ] && die "$public already has $tag published: bump \"version\" in src-tauri/tauri.conf.json and Cargo.toml."

dist="$ROOT/build/release/dist"
work="$ROOT/build/release"

# ---------------------------------------------------------------------------------------------------
# latest.json and SHA256SUMS from the draft's files, then public (release.yml's publish job)
publish_draft() {
    [ "$(gh release view "$tag" --repo "$public" --json isDraft -q .isDraft 2>/dev/null || true)" = true ] ||
        die "$public has no draft $tag to publish."
    local pub="$work/publish"
    rm -rf "$pub" && mkdir -p "$pub"
    say "the draft's files"
    gh release download "$tag" --repo "$public" --dir "$pub"
    rm -f "$pub/SHA256SUMS" "$pub/latest.json"
    for f in XI-on-Mac-macos-arm64.zip XI-on-Mac-macos-arm64.app.tar.gz XI-on-Mac-macos-arm64.app.tar.gz.sig \
             XI-on-Anything-windows-x64-setup.exe XI-on-Anything-windows-x64-setup.exe.sig \
             XI-on-Anything-linux-x86_64.AppImage XI-on-Anything-linux-x86_64.AppImage.sig \
             XI-on-Anything-linux-aarch64.AppImage XI-on-Anything-linux-aarch64.AppImage.sig; do
        [ -f "$pub/$f" ] || die "the draft has no $f: build that platform first (--only)."
    done
    (cd "$pub" && shasum -a 256 -- * > SHA256SUMS)
    TAG="$tag" VERSION="$version" PUBLIC_REPO="$public" python3 - "$pub" <<'EOF'
import datetime, json, os, sys
os.chdir(sys.argv[1])
tag, base = os.environ['TAG'], 'https://github.com/%s/releases/download/%s/' % (os.environ['PUBLIC_REPO'], os.environ['TAG'])
files = {'darwin-aarch64': 'XI-on-Mac-macos-arm64.app.tar.gz',
         'windows-x86_64': 'XI-on-Anything-windows-x64-setup.exe',
         'linux-x86_64': 'XI-on-Anything-linux-x86_64.AppImage',
         'linux-aarch64': 'XI-on-Anything-linux-aarch64.AppImage'}
platforms = {p: {'signature': open(f + '.sig').read().strip(), 'url': base + f} for p, f in files.items()}
json.dump({'version': os.environ['VERSION'], 'notes': 'XI on Anything ' + tag,
           'pub_date': datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ'),
           'platforms': platforms}, open('latest.json', 'w'), indent=1)
EOF
    cat "$pub/SHA256SUMS" "$pub/latest.json"
    if [ "$publish" = ask ]; then
        printf '\nPublish %s on %s? Every installed launcher will update to it. [y/N] ' "$tag" "$public"
        read -r answer
        case "$answer" in y|Y|yes) ;; *) echo "Left as a draft: run again with --publish-only to publish."; exit 0 ;; esac
    fi
    local commit
    # the tag's commit when it is tagged already (a draft the workflow built), else this one
    commit="$(git rev-parse -q --verify "refs/tags/$tag^{commit}" || git rev-parse HEAD)"
    cat > "$pub/notes.md" <<EOF
**macOS** (Apple silicon): paste into Terminal

\`\`\`bash
curl -fsSL https://raw.githubusercontent.com/$public/main/install.sh | bash
\`\`\`

**Windows**: download and run [XI-on-Anything-windows-x64-setup.exe](https://github.com/$public/releases/download/$tag/XI-on-Anything-windows-x64-setup.exe). If Windows says it protected your PC, click *More info*, then *Run anyway*.

**Linux and the Steam Deck**: download [XI-on-Anything-linux-x86_64.AppImage](https://github.com/$public/releases/download/$tag/XI-on-Anything-linux-x86_64.AppImage) (or [the aarch64 one](https://github.com/$public/releases/download/$tag/XI-on-Anything-linux-aarch64.AppImage) for arm64), make it executable and run it.

Installed launchers update themselves. Built from commit \`${commit:0:12}\`.
EOF
    say "publishing $tag"
    gh release upload "$tag" --repo "$public" --clobber "$pub/SHA256SUMS" "$pub/latest.json"
    # public only now, with every file in place, so install.sh and launchers never see a release
    # with files missing
    gh release edit "$tag" --repo "$public" --title "XI on Anything $version" --notes-file "$pub/notes.md" --draft=false
    if ! git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
        git tag -a "$tag" -m "XI on Anything $version"
        # the tag only: release.yml runs on tags, and here it would only fail on billing or
        # build again; delete the workflow's tag trigger before pushing tags if Actions comes back
        echo "Tagged $tag here; push it with: git push origin $tag"
    fi
    echo "Published: https://github.com/$public/releases/tag/$tag"
}

if [ "$publish_only" = 1 ]; then
    publish_draft
    exit 0
fi

# ---------------------------------------------------------------------------------------------------
# checks before a long build
[ -z "$(git status --porcelain)" ] || die "Commit (or stash) the changes first: a release is built from a commit."
git fetch -q origin
[ "$(git rev-list --count HEAD..origin/main)" = 0 ] || echo "note: HEAD is behind origin/main." >&2
if [ -z "${TAURI_SIGNING_PRIVATE_KEY:-}" ]; then
    die "Set TAURI_SIGNING_PRIVATE_KEY (the updater key or its file) and TAURI_SIGNING_PRIVATE_KEY_PASSWORD."
fi
if [ -f "$TAURI_SIGNING_PRIVATE_KEY" ]; then
    TAURI_SIGNING_PRIVATE_KEY="$(cat "$TAURI_SIGNING_PRIVATE_KEY")"
fi
export TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}"
command -v npx >/dev/null || die "node (npx) is not installed."
LLVM="$(brew --prefix llvm 2>/dev/null || echo /opt/homebrew/opt/llvm)/bin"
if want win; then
    command -v cargo-xwin >/dev/null || die "cargo-xwin is not installed (cargo install --locked cargo-xwin)."
    [ -x "$LLVM/clang-cl" ] && [ -x "$LLVM/llvm-rc" ] || die "Homebrew's llvm is not installed (brew install llvm lld)."
    command -v lld-link >/dev/null || [ -x "$LLVM/lld-link" ] || die "lld-link is not installed (brew install lld)."
    rustup target list --installed | grep -qx x86_64-pc-windows-msvc || rustup target add x86_64-pc-windows-msvc
fi
if want linux || want win; then
    docker info >/dev/null 2>&1 || die "Docker is not running (Linux builds in it, and Windows' makensis runs in it)."
fi

rm -rf "$dist" && mkdir -p "$dist"

# ---------------------------------------------------------------------------------------------------
if want mac; then
    say "macOS"
    (
        cd src-tauri
        npx --yes "$tauri_cli" build --bundles app
        app="target/release/bundle/macos/XI on Anything.app"
        # one ad hoc signature over the whole bundle, resources included (no Apple Developer ID yet),
        # which launchers up to v0.1.3 check before they swap it in
        codesign --force --deep --sign - "$app"
        codesign --verify --deep --strict "$app"
        # the zip keeps the old name, which launchers up to v0.1.3 look for; the app renames itself
        # when it first runs (appicon.rs)
        old="$(mktemp -d)/XI on Mac.app"
        ditto "$app" "$old"
        ditto -c -k --keepParent "$old" "$dist/XI-on-Mac-macos-arm64.zip"
        # the updater's archive of the signed app (Tauri's own was packed before codesign)
        tar -C "$(dirname "$app")" -czf "$dist/XI-on-Mac-macos-arm64.app.tar.gz" "XI on Anything.app"
        npx --yes "$tauri_cli" signer sign "$dist/XI-on-Mac-macos-arm64.app.tar.gz"
    )
fi

# ---------------------------------------------------------------------------------------------------
if want win; then
    say "Windows (cargo-xwin)"
    (
        cd src-tauri
        # clang-cl (the cc crate's C, for a provider's sources), llvm-rc (the icon and version) and
        # lld-link from Homebrew's llvm; the MSVC CRT and Windows SDK come from cargo-xwin's download.
        # makensis is tools/nsis's, in Docker: Homebrew's 3.13 dies with std::bad_alloc on any script.
        docker build -q -t xi-launcher-nsis "$ROOT/tools/nsis" >/dev/null
        export PATH="$ROOT/tools/nsis:$LLVM:$PATH"
        npx --yes "$tauri_cli" build --runner cargo-xwin --target x86_64-pc-windows-msvc --bundles nsis
        setup="$(ls target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe | head -1)"
        [ -f "$setup.sig" ] || die "no updater signature beside $setup"
        cp "$setup" "$dist/XI-on-Anything-windows-x64-setup.exe"
        cp "$setup.sig" "$dist/XI-on-Anything-windows-x64-setup.exe.sig"
    )
fi

# ---------------------------------------------------------------------------------------------------
if want linux; then
    # one AppImage per arch, each built in a Docker box of that arch
    # amd64's image and volumes keep their names from before arm64, and so their caches
    for docker_arch in amd64:x86_64: arm64:aarch64:-arm64; do
        platform=${docker_arch%%:*} arch=${docker_arch#*:} suffix=${docker_arch##*:}
        arch=${arch%%:*}
        say "Linux (Docker, linux/$platform)"
        docker build --platform "linux/$platform" -t "xi-launcher-linux$suffix" tools/linux
        # its own target folder and cargo registry, apart from the Mac's, in Docker volumes: on the
        # macOS bind mount linuxdeploy's copies into the AppDir fail (Permission denied). The key by
        # name only, so it stays off the command line.
        docker run --rm --platform "linux/$platform" -v "$ROOT":/src -w /src \
            -v "xi-launcher-cargo-registry$suffix":/opt/cargo/registry \
            -v "xi-launcher-linux-target$suffix":/target -e CARGO_TARGET_DIR=/target \
            -e TAURI_SIGNING_PRIVATE_KEY -e TAURI_SIGNING_PRIVATE_KEY_PASSWORD \
            "xi-launcher-linux$suffix" tools/linux/appimage.sh
        cp "build/XI-on-Anything-linux-$arch.AppImage" "$dist/"
        # the updater's signature of that AppImage (appimage.sh packs after Tauri, so Tauri's own is
        # of another file)
        npx --yes "$tauri_cli" signer sign "$dist/XI-on-Anything-linux-$arch.AppImage"
    done
fi

ls -l "$dist"

# ---------------------------------------------------------------------------------------------------
say "uploading to the draft $tag on $public"
if [ -z "$draft" ]; then
    gh release create "$tag" --repo "$public" --draft --title "XI on Anything $version" --notes "Building."
    draft=true
fi
gh release upload "$tag" --repo "$public" --clobber "$dist"/*

if [ "$publish" = no ]; then
    echo "Uploaded to the draft $tag. Publish once every platform is there: tools/release_local.sh --publish-only"
    exit 0
fi
publish_draft
