#!/bin/bash
# Xcode build phase (gen/apple/project.yml): what lets the app make the game on the phone, copied into
# the app from XI_BUNDLE (xi-on-anything's build/ios-<sdk>/bundle, made by its tools/build_ios.py
# toolchain): CPython's standard library and extension modules (as the frameworks iOS loads, by the
# XCframework's own script), the translator's packages (pysite/), capstone's library (Frameworks/), and
# the kit and translator (xi/). None of it is game code. Without XI_BUNDLE the app plays only a game
# library made on a Mac.
set -euo pipefail
[ -n "${XI_BUNDLE:-}" ] || exit 0
APP="$CODESIGNING_FOLDER_PATH"
echo "game toolchain from $XI_BUNDLE"
# an unsigned build (the .ipa Sideloadly signs): CPython's utilities sign ad hoc, Sideloadly re-signs
: "${EXPANDED_CODE_SIGN_IDENTITY:=-}" "${EXPANDED_CODE_SIGN_IDENTITY_NAME:=ad hoc}"
export EXPANDED_CODE_SIGN_IDENTITY EXPANDED_CODE_SIGN_IDENTITY_NAME
# CPython's utilities expect the XCframework under PROJECT_DIR
export PROJECT_DIR="$XI_BUNDLE"
source "$XI_BUNDLE/Python.xcframework/build/utils.sh"
install_python Python.xcframework
rsync -a --delete "$XI_BUNDLE/site/" "$APP/pysite/"
rsync -a --delete "$XI_BUNDLE/xi/" "$APP/xi/"
mkdir -p "$APP/Frameworks"
cp -f "$XI_BUNDLE/libcapstone.dylib" "$APP/Frameworks/libcapstone.dylib"
rsync -a --delete "$XI_BUNDLE/Python.xcframework/${XI_PYTHON_SLICE:?}/Python.framework/" "$APP/Frameworks/Python.framework/"
/usr/bin/codesign --force --sign "$EXPANDED_CODE_SIGN_IDENTITY" --timestamp=none "$APP/Frameworks/libcapstone.dylib"
/usr/bin/codesign --force --sign "$EXPANDED_CODE_SIGN_IDENTITY" --timestamp=none "$APP/Frameworks/Python.framework"
