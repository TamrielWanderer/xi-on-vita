#!/bin/zsh
# Simulate a fresh install of the launcher on macOS by moving everything it (and host64) keeps
# aside, and put it all back afterwards. Nothing is deleted.
#
#   tools/fresh-install.sh stash     move the state into $STASH
#   tools/fresh-install.sh restore   move it back
#
# The dev checkout beside this repository (../ffxi-pc/xi-on-anything) is stashed too: installer::source()
# falls back to it when the launcher has no sources of its own, which a fresh machine would not
# have. Keychain passwords (service com.rubymatrix.xi-launcher) are left alone; without
# launcher.json no account refers to them.

set -eu

ID=com.rubymatrix.xi-launcher
STASH="$HOME/.xi-launcher-fresh-install-stash"
REPO_PARENT="$(cd "$(dirname "$0")/../.." && pwd)"

# paths relative to $HOME, or absolute
ITEMS=(
  "Library/Application Support/$ID"
  "Library/Application Support/xi-on-anything"
  "Library/Application Support/FFXIRecompile"
  "Library/WebKit/$ID"
  "Library/Caches/$ID"
  "Library/Saved Application State/$ID.savedState"
  "Applications/Final Fantasy XI.app"
  "/Applications/Final Fantasy XI.app"
  "$REPO_PARENT/ffxi-pc/xi-on-anything"
)

abs() { [[ "$1" = /* ]] && print -r -- "$1" || print -r -- "$HOME/$1"; }
key() { print -r -- "${1//\//__}"; }

if pgrep -xq "ffxi-launcher" || pgrep -xq "FFXI Launcher"; then
  echo "quit the launcher first" >&2
  exit 1
fi

case "${1:-}" in
  stash)
    if [[ -e "$STASH" ]]; then
      echo "$STASH already exists: restore first" >&2
      exit 1
    fi
    mkdir -p "$STASH"
    for item in "${ITEMS[@]}"; do
      src="$(abs "$item")"
      if [[ -e "$src" || -L "$src" ]]; then
        mv "$src" "$STASH/$(key "$src")"
        echo "stashed  $src"
      fi
    done
    if defaults read "$ID" >/dev/null 2>&1; then
      defaults export "$ID" "$STASH/preferences.plist"
      defaults delete "$ID"
      echo "stashed  defaults $ID"
    fi
    echo "fresh: run the launcher. Put things back with: $0 restore"
    ;;
  restore)
    if [[ ! -d "$STASH" ]]; then
      echo "nothing stashed at $STASH" >&2
      exit 1
    fi
    for item in "${ITEMS[@]}"; do
      dst="$(abs "$item")"
      saved="$STASH/$(key "$dst")"
      if [[ -e "$saved" || -L "$saved" ]]; then
        if [[ -e "$dst" || -L "$dst" ]]; then
          # what the fresh run created; kept beside the original for a look
          mv "$dst" "$dst.fresh-$(date +%Y%m%d-%H%M%S)"
          echo "moved fresh-run copy aside: $dst.fresh-*"
        fi
        mkdir -p "$(dirname "$dst")"
        mv "$saved" "$dst"
        echo "restored $dst"
      fi
    done
    if [[ -f "$STASH/preferences.plist" ]]; then
      defaults import "$ID" "$STASH/preferences.plist"
      rm "$STASH/preferences.plist"
      echo "restored defaults $ID"
    fi
    rmdir "$STASH"
    ;;
  *)
    echo "usage: $0 stash|restore" >&2
    exit 2
    ;;
esac
