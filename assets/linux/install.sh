#!/bin/sh
# Ставит kvak для текущего пользователя, без root. Удаление: install.sh --remove
set -eu
cd "$(dirname "$0")"
bin=$HOME/.local/bin
data=${XDG_DATA_HOME:-$HOME/.local/share}
desktop=$data/applications/kvak.desktop
icon=$data/icons/hicolor/512x512/apps/kvak.png
if [ "${1:-}" = --remove ]; then
    rm -f "$bin/kvak" "$desktop" "$icon"
    echo "kvak is removed. Your sounds are still in $data/kvak"
    exit 0
fi
install -Dm755 kvak "$bin/kvak"
install -Dm644 kvak.png "$icon"
install -Dm644 kvak.desktop "$desktop"
# Меню приложений не обязано знать про ~/.local/bin.
sed -i "s|^Exec=kvak|Exec=\"$bin/kvak\"|" "$desktop"
command -v pactl >/dev/null || echo "pactl is missing: install pulseaudio-utils (libpulse on Arch)"
echo "Installed: $bin/kvak"
