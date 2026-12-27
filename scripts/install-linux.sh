#!/usr/bin/env bash
# Per-user install. The SSH client relies on this fixed path on the Ubuntu side.
set -euo pipefail
cd "$(dirname "$0")"
if [[ "$(uname -s)" != Linux ]]; then
    echo 'Run this installer on Linux.' >&2
    exit 1
fi
if [[ -x ./chime-desktop && -f ./pet.png ]]; then
    binary=./chime-desktop
    artwork=./pet.png
else
    cd ..
    if [[ $# == 0 ]]; then
        bash scripts/build-release.sh
    fi
    binary="${1:-${CARGO_TARGET_DIR:-target}/release/chime-desktop}"
    artwork=crates/chime-desktop/assets/pet.png
fi
[[ -x "$binary" && -f "$artwork" ]] || { echo 'Missing executable or icon.' >&2; exit 1; }
prefix="$HOME/.local"
app="$prefix/lib/chime"
applications="${XDG_DATA_HOME:-$prefix/share}/applications"
mkdir -p "$app" "$prefix/bin" "$applications"
cmd="$prefix/bin/chime-desktop"
if [[ -e "$cmd" || -L "$cmd" ]]; then
    if [[ ! -L "$cmd" || "$(readlink "$cmd")" != "$app/chime-desktop" ]]; then
        echo "An unrelated executable already exists at $cmd" >&2
        exit 1
    fi
fi
# Use a replacement file so an open application can finish its current session.
stage=$(mktemp "$app/.install.XXXXXXXX")
install -m 755 "$binary" "$stage"
mv -f "$stage" "$app/chime-desktop"
install -m 644 "$artwork" "$app/pet.png"
if [[ ! -L "$cmd" ]]; then ln -s "$app/chime-desktop" "$cmd"; fi
desktop="$applications/io.github.liyian2.chime.desktop"
cat > "$desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Chime
Comment=Tasks, daily notes and reminders
Comment[zh_CN]=待办、日常记录与轻提醒
Exec="$app/chime-desktop"
Icon=$app/pet.png
Terminal=false
Categories=Utility;
StartupNotify=false
DESKTOP
echo "Installed Chime in $app"
