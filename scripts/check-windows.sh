#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Checks the zip and the installer from dist: portable mode, silent install, update over a
# running program, uninstall.
#   scripts/check-windows.sh
# Runs on Windows (Git Bash) and under Wine. It installs hitpad for the current user and removes
# it, so it does not run where hitpad is already installed.
set -euo pipefail
cd "$(dirname "$0")/.."

if command -v cygpath >/dev/null; then
    win() { "$@"; }
    unix() { cygpath -u "$1"; }
    native() { cygpath -m "$1"; }
    # Otherwise Git Bash takes the /S and /v switches for paths.
    export MSYS_NO_PATHCONV=1
else
    win() { wine "$@"; }
    unix() { winepath -u "$1"; }
    native() { echo "$1"; }
fi

fail() { echo "ERROR: $*" >&2; exit 1; }
ok() { echo "  ok: $*"; }
# until_ok <seconds> <command...>
until_ok() {
    local end=$((SECONDS + $1)); shift
    until "$@" >/dev/null 2>&1; do
        ((SECONDS < end)) || return 1
        sleep 0.2
    done
}
folder() { unix "$(win cmd /c "echo %$1%" | tr -d '\r')"; }
reg_value() { win reg query "$1" /v "$2" 2>/dev/null | tr -d '\r' | sed -n 's/.*REG_[A-Z]*  *//p'; }

shopt -s nullglob
zip=(dist/hitpad-*-windows-x64-portable.zip) setup=(dist/hitpad-*-windows-x64-setup.exe)
[[ ${#zip[@]} == 1 && ${#setup[@]} == 1 ]] || fail "dist must hold one zip and one installer"

data=$(folder APPDATA)/hitpad
home=$(folder LOCALAPPDATA)/Programs/hitpad
menu=$(folder APPDATA)/Microsoft/Windows/"Start Menu"/Programs/hitpad.lnk
uninstall='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\hitpad'
open_with='HKCU\Software\Classes\Applications\hitpad.exe\shell\open\command'
[[ ! -e $data && ! -e $home ]] || fail "hitpad is already here: $data or $home"

tmp=$(mktemp -d)
exe=
cleanup() {
    [[ -z $exe ]] || win "$exe" quit >/dev/null 2>&1 || true
    rm -rf "$tmp"
}
trap cleanup EXIT

echo "Portable version"
# Git Bash has no unzip. Python is here anyway: bundle-windows.sh needs it.
"$(command -v python3 || command -v python)" -m zipfile -e "${zip[0]}" "$(native "$tmp")"
exe=$tmp/hitpad/hitpad.exe
! grep -aqiE 'vcruntime140|msvcp140|libgcc_s|libstdc|libwinpthread' "$exe" || fail "the program needs DLLs it does not bring"
win "$exe" --hidden &
until_ok 30 win "$exe" status || fail "the program does not answer"
[[ -f $tmp/hitpad/hitpad-data/instance.port ]] || fail "the data is not in hitpad-data"
[[ ! -e $data ]] || fail "the portable version writes to $data"
ok "the data is next to the program"
# A terminal sees the answer and the exit code only through hitpad.com.
com=${exe%.exe}.com
[[ $(win "$com" status --json | tr -d '\r') == {* ]] || fail "hitpad.com does not answer"
! win "$com" play no-such-sound >/dev/null 2>&1 || fail "hitpad.com hides an error"
ok "commands in a terminal"
win "$exe" quit
wait $! || fail "the program ended with an error"
ok "quit closes it"

echo "Install"
win "${setup[0]}" /S || fail "the installer returned $?"
exe=$home/hitpad.exe
for file in "$exe" "$home/hitpad.com" "$home/LICENSES.txt" "$home/uninstall.exe" "$menu"; do
    [[ -f $file ]] || fail "missing $file"
done
version=$(win "$exe" version | tr -d '\r')
[[ $version == "hitpad $(reg_value "$uninstall" DisplayVersion)" ]] || fail "the versions differ: $version"
[[ -n $(win reg query "$open_with" 2>/dev/null) ]] || fail "not in “Open with”"
ok "$version, Start menu, “Open with”"

echo "Update over a running program"
win "$exe" --hidden &
old=$!
until_ok 30 win "$exe" status || fail "the program does not answer"
win "${setup[0]}" /S || fail "the installer returned $?"
wait $old || fail "the old program ended with an error"
until_ok 30 win "$exe" status || fail "the program did not start after the update"
ok "the old one is closed, the new one runs"

echo "Uninstall"
win "$home/uninstall.exe" /S
# A copy in a temporary folder does the removing, uninstall.exe itself returns at once.
until_ok 30 test ! -e "$home" || fail "still there: $home"
[[ ! -e $menu ]] || fail "still there: $menu"
! win reg query "$uninstall" >/dev/null 2>&1 || fail "the entry in Settings is still there"
! win reg query "$open_with" >/dev/null 2>&1 || fail "“Open with” is still there"
[[ -f $data/settings.json || -d $data/sounds ]] || fail "the silent uninstall erased the data"
exe=
rm -rf "$data"
ok "the program is gone, sounds and settings are in place"
