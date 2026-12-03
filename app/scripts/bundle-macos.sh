#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
REPO="$(cd "$ROOT/.." && pwd)"

package_version() {
    awk '
        /^\[package\]$/ { in_package = 1; next }
        /^\[/ { in_package = 0 }
        in_package && /^[[:space:]]*version[[:space:]]*=/ {
            sub(/^[^"]*"/, ""); sub(/".*$/, ""); print; exit
        }
    ' "$1"
}
VERSION="$(package_version "$REPO/Cargo.toml")"
APP_VERSION="$(package_version "$ROOT/Cargo.toml")"
if [[ -z "$VERSION" || -z "$APP_VERSION" ]]; then
    echo "Could not read the root and app package versions from Cargo.toml" >&2
    exit 1
fi
if [[ "$VERSION" != "$APP_VERSION" ]]; then
    echo "Package versions must match: root $VERSION, app $APP_VERSION" >&2
    exit 1
fi

ZIG="${ZIG:-zig}"
if ! ZIG_VERSION="$("$ZIG" version 2>/dev/null)"; then
    echo "Could not run Zig at '$ZIG'. Install Zig 0.17.x on PATH or set ZIG to its executable." >&2
    exit 1
fi
case "$ZIG_VERSION" in
    0.17.*) ;;
    *)
        echo "Treadle requires Zig 0.17.x; '$ZIG' reports '$ZIG_VERSION'. Set ZIG to a Zig 0.17 executable or put it on PATH." >&2
        exit 1
        ;;
esac
export ZIG

GHOSTTY_CACHE_ENV="$(python3 "$REPO/scripts/pty-host-upgrade-fixture.py" --repo "$REPO" --cache-env)"
eval "$GHOSTTY_CACHE_ENV"
unset GHOSTTY_CACHE_ENV ZIG_LOCAL_PKG_DIR

export TREADLE_BUNDLE_STAMP="$(uuidgen)"
cargo build --release --offline
cargo build --release --offline --manifest-path "$REPO/Cargo.toml"

APP="$ROOT/target/release/Treadle.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp target/release/treadle-app "$APP/Contents/MacOS/treadle-workbench"
cp "$REPO/target/release/treadle" "$APP/Contents/MacOS/treadle"
cp "$REPO/target/release/treadle-pty-host" "$APP/Contents/MacOS/treadle-pty-host"
chmod 755 "$APP/Contents/MacOS/treadle-workbench"
chmod 755 "$APP/Contents/MacOS/treadle"
chmod 755 "$APP/Contents/MacOS/treadle-pty-host"
mkdir -p "$APP/Contents/Resources"
cp assets/icon/Treadle.icns "$APP/Contents/Resources/Treadle.icns"
cp "$REPO/LICENSE" "$APP/Contents/Resources/LICENSE"
python3 "$REPO/scripts/third-party-notices.py" "$APP/Contents/Resources/THIRD_PARTY_NOTICES.md"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>dev.treadle.workbench</string>
    <key>CFBundleName</key><string>Treadle</string>
    <key>CFBundleDisplayName</key><string>Treadle</string>
    <key>CFBundleExecutable</key><string>treadle-workbench</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleIconFile</key><string>Treadle</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSAppSleepDisabled</key><true/>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
</dict>
</plist>
PLIST

IDENTITY="${CODESIGN_IDENTITY:-}"
if [[ -z "$IDENTITY" ]]; then
    # Use the first valid identity's hash: certificate names need not be unique.
    IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null | awk '
        /^[[:space:]]*[0-9]+\)/ && length($2) == 40 && $2 ~ /^[[:xdigit:]]+$/ && /"Apple Development[: ]/ {
            print $2; exit
        }
    ')" || IDENTITY=""
fi
if [[ -z "$IDENTITY" || "$IDENTITY" == "-" ]]; then
    IDENTITY="-"
    echo "Warning: ad-hoc signing; no Apple Development identity selected." >&2
fi

# Developer ID signing with hardened runtime and notarization is a later step.
# Suppress signing diagnostics so identity names and emails never reach the output.
if ! codesign --force --sign "$IDENTITY" "$APP/Contents/MacOS/treadle" >/dev/null 2>&1 ||
   ! codesign --force --sign "$IDENTITY" --identifier dev.treadle.pty-host "$APP/Contents/MacOS/treadle-pty-host" >/dev/null 2>&1 ||
   ! codesign --force --sign "$IDENTITY" "$APP" >/dev/null 2>&1; then
    echo "App signing failed. Check CODESIGN_IDENTITY and keychain access." >&2
    exit 1
fi
codesign --verify "$APP"
codesign --verify --strict "$APP/Contents/MacOS/treadle-pty-host"
if [[ "$IDENTITY" == "-" ]]; then
    echo "ad-hoc"
else
    echo "signed with Apple Development identity"
fi
printf '%s\n' "$APP"
