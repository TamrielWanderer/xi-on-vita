#!/bin/bash
# The iOS app: the launcher, and what it needs to make the game on the phone (no game code in it).
#
#   scripts/ios-build.sh sim                 the simulator's app (debug)
#   scripts/ios-build.sh device [team]       a device's app (debug), signed by Xcode for team's profile
#   scripts/ios-build.sh ipa                 build/ios/XI-on-Anything.ipa: release, unsigned, for Sideloadly
#
# XI_ROOT: the xi-on-anything checkout (default: the one this folder is in), whose
# tools/build_ios.py toolchain makes build/ios-<sdk>/bundle first (it needs LLVM and
# CPython built for iOS: see its docs/platforms/ios-dev.md). XI_BUNDLE_ID: the app id (a free team's
# own; default com.rubymatrix.xionanything).
set -euo pipefail
HERE="$(cd "$(dirname "$0")/.." && pwd)"
XI_ROOT="${XI_ROOT:-$(cd "$HERE/.." && pwd)}"
MODE="${1:-sim}"
case "$MODE" in
  sim) SDK=iphonesimulator RT=aarch64-apple-ios-sim CONF=debug DEST='generic/platform=iOS Simulator' SLICE=ios-arm64_x86_64-simulator ;;
  device) SDK=iphoneos RT=aarch64-apple-ios CONF=debug DEST='generic/platform=iOS' SLICE=ios-arm64 ;;
  ipa) SDK=iphoneos RT=aarch64-apple-ios CONF=release DEST='generic/platform=iOS' SLICE=ios-arm64 ;;
  *) echo "usage: $0 sim|device [team]|ipa" >&2; exit 2 ;;
esac
export LANG=en_US.UTF-8
OUT="$HERE/build/ios"
mkdir -p "$OUT"
BUNDLE="$XI_ROOT/build/ios-$SDK/bundle"
if [ ! -f "$BUNDLE/toolchain.json" ]; then
  echo "> python3 tools/build_ios.py toolchain --sdk $SDK (in $XI_ROOT)"
  (cd "$XI_ROOT" && "${PYTHON:-python3.14}" tools/build_ios.py toolchain --sdk "$SDK" ${XI_IOS_ARGS:-})
fi

cd "$HERE/src-tauri"
CARGO_PROFILE=$([ "$CONF" = release ] && echo ios-release || echo dev)
CARGO_OUT=$([ "$CONF" = release ] && echo ios-release || echo debug)
# the library alone (the crate's other kinds would link the game toolchain's symbols, which the app has)
cargo rustc --lib --crate-type staticlib --target "$RT" --features tauri/custom-protocol --profile "$CARGO_PROFILE"
mkdir -p "gen/apple/Externals/arm64/$CONF" gen/apple/assets
cp "target/$RT/$CARGO_OUT/libffxi_launcher_lib.a" "gen/apple/Externals/arm64/$CONF/libapp.a"
LDF=$(python3 -c "
import json, shlex; j = json.load(open('$BUNDLE/toolchain.json'))
print(' '.join(shlex.quote(a) for a in [j['library']] + j['archives'] + j['flags']))")
# Tauri's and its plugins' Swift libraries (swift-rs): a release (LTO) archive leaves them out
for a in $(ls -t target/"$RT"/"$CARGO_OUT"/build/*/out/swift-rs/*/out/Products/*/lib*.a 2>/dev/null | awk -F/ '!seen[$NF]++'); do
  LDF="$LDF $PWD/$a"
done

SIGN=()
case "$MODE" in
  device) SIGN=(DEVELOPMENT_TEAM="${2:?team id}" CODE_SIGN_STYLE=Automatic PRODUCT_BUNDLE_IDENTIFIER="${XI_BUNDLE_ID:-com.rubymatrix.xionanything}") ;;
  ipa) SIGN=(CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO CODE_SIGN_IDENTITY= PRODUCT_BUNDLE_IDENTIFIER="${XI_BUNDLE_ID:-com.rubymatrix.xionanything}") ;;
esac
cd gen/apple
XI_BUNDLE="$BUNDLE" XI_PYTHON_SLICE="$SLICE" xcodebuild -project ffxi-launcher.xcodeproj -scheme ffxi-launcher_iOS -sdk "$SDK" \
  -configuration "$CONF" -destination "$DEST" -derivedDataPath "$OUT/dd-$MODE" ARCHS=arm64 XI_PREBUILT_RUST=1 \
  "OTHER_LDFLAGS=\$(inherited) $LDF" ${SIGN[@]+"${SIGN[@]}"} build > "$OUT/xcodebuild-$MODE.log" 2>&1 ||
  { grep -E 'error' -A3 "$OUT/xcodebuild-$MODE.log" | head -40; echo "failed: $OUT/xcodebuild-$MODE.log" >&2; exit 1; }
APP=$(find "$OUT/dd-$MODE/Build/Products" -maxdepth 2 -name "*.app" | head -1)
if [ "$MODE" = ipa ]; then
  # Sideloadly signs every binary in it (the app, its frameworks, libcapstone) with the player's account
  rm -rf "$OUT/Payload" "$OUT/XI-on-Anything.ipa"
  mkdir -p "$OUT/Payload"
  cp -R "$APP" "$OUT/Payload/"
  find "$OUT/Payload" -name '*.dSYM' -prune -exec rm -rf {} +
  (cd "$OUT" && zip -qry XI-on-Anything.ipa Payload)
  rm -rf "$OUT/Payload"
  echo "built $OUT/XI-on-Anything.ipa ($(du -h "$OUT/XI-on-Anything.ipa" | cut -f1))"
else
  echo "built $APP ($(du -sh "$APP" | cut -f1))"
fi
