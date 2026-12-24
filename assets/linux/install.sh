#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# Installs hitpad for the current user, without root. To remove: install.sh --remove
set -eu
cd "$(dirname "$0")"
bin=$HOME/.local/bin
data=${XDG_DATA_HOME:-$HOME/.local/share}
desktop=$data/applications/hitpad.desktop
icon=$data/icons/hicolor/512x512/apps/hitpad.png
if [ "${1:-}" = --remove ]; then
    rm -f "$bin/hitpad" "$desktop" "$icon"
    echo "hitpad is removed. Your sounds are still in $data/hitpad"
    exit 0
fi
install -Dm755 hitpad "$bin/hitpad"
install -Dm644 hitpad.png "$icon"
install -Dm644 hitpad.desktop "$desktop"
# The app menu does not have to know about ~/.local/bin.
sed -i "s|^Exec=hitpad|Exec=\"$bin/hitpad\"|" "$desktop"
command -v pactl >/dev/null || echo "pactl is missing: install pulseaudio-utils (libpulse on Arch)"
echo "Installed: $bin/hitpad"
