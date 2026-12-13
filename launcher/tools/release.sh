#!/bin/bash
# Release the launcher: checks the version, then tags this commit v<version> and pushes the tag. The
# push runs .github/workflows/launcher-release.yml, which builds macOS, Windows, Linux, Android
# and iOS and publishes them together as a release of this repository (its install.sh installs the
# latest one, and launchers update from it). Only launcher builds are full releases here: mark any
# other release as a pre-release, or installed launchers take it for an update.
#
#   tools/release.sh       release v<version> from src-tauri/tauri.conf.json
#
# Bump "version" in src-tauri/tauri.conf.json (and Cargo.toml) for each release, and commit it: a
# release is built from a commit, and the workflow checks the tag matches the version. The tag is
# the only thing that runs the workflow.
#
# Without GitHub Actions (billing, an outage): tools/release_local.sh builds and publishes from a Mac.
#
set -euo pipefail
cd "$(dirname "$0")/.."

public="$(gh repo view --json nameWithOwner -q .nameWithOwner)"
version="$(python3 -c 'import json; print(json.load(open("src-tauri/tauri.conf.json"))["version"])' 2>/dev/null ||
           python -c 'import json; print(json.load(open("src-tauri/tauri.conf.json"))["version"])')"
tag="v$version"
cargo_version="$(sed -n 's/^version = "\(.*\)"/\1/p' src-tauri/Cargo.toml | head -1)"
if [ "$cargo_version" != "$version" ]; then
    echo "tauri.conf.json says $version, Cargo.toml $cargo_version: make them the same." >&2
    exit 1
fi
if [ -n "$(git status --porcelain)" ]; then
    echo "Commit (or stash) the changes first: a release is built from a commit." >&2
    exit 1
fi
# a draft is a failed run's, which the workflow reuses
if [ "$(gh release view "$tag" --repo "$public" --json isDraft -q .isDraft 2>/dev/null)" = false ]; then
    echo "$public already has $tag: bump \"version\" in src-tauri/tauri.conf.json." >&2
    exit 1
fi
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    echo "$tag is tagged here already (a release that failed?): delete the tag, or bump the version." >&2
    exit 1
fi
git push origin HEAD
git tag -a "$tag" -m "XI on Anything $version"
git push origin "$tag"
repo="$(gh repo view --json nameWithOwner -q .nameWithOwner)"
echo "Building $tag: https://github.com/$repo/actions (publishes to https://github.com/$public/releases/tag/$tag)"
