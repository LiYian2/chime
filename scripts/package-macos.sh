#!/usr/bin/env bash
# Build a local app, or package an existing binary (paths relative to the repo root).
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ "$(uname -s)" != Darwin ]]; then
    echo 'Packaging Chime.app requires macOS.' >&2
    exit 1
fi

case $# in
    0)
        bash scripts/build-release.sh
        release="${CARGO_TARGET_DIR:-target}/release"
        binary="$release/chime-desktop"
        bundle="$release/Chime.app"
        ;;
    2)
        binary=$1
        bundle=$2
        ;;
    *)
        echo "Usage: $0 [path/to/chime-desktop path/to/Chime.app]" >&2
        exit 2
        ;;
esac

if [[ ! -f "$binary" || ! -x "$binary" || "$bundle" != *.app ]]; then
    echo 'Expected an executable and a destination ending in .app.' >&2
    exit 1
fi

version=$(awk -F'"' '/^version = / {print $2; exit}' Cargo.toml)
numeric_version=${version%%-*}
contents="$bundle/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 "$binary" "$contents/MacOS/chime-desktop"
install -m 644 crates/chime-desktop/assets/Chime.icns "$contents/Resources/Chime.icns"
cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>io.github.liyian2.chime</string>
    <key>CFBundleName</key><string>Chime</string>
    <key>CFBundleIconFile</key><string>Chime.icns</string>
    <key>CFBundleExecutable</key><string>chime-desktop</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$numeric_version</string>
    <key>CFBundleVersion</key><string>$numeric_version</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

plutil -lint "$contents/Info.plist"
# Ad-hoc signing needs no developer certificate and does not notarize the app.
codesign --force --sign - "$bundle"
codesign --verify --strict "$bundle"
printf 'Created %s\n' "$bundle"
