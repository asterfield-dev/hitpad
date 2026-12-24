#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Makes the portable zip and the installer for Windows:
#   scripts/bundle-windows.sh [--fast] [path to hitpad.exe]
# --fast  the profile release instead of dist, without the long full LTO
# With a path nothing is built. hitpad-console.exe has to lie beside hitpad.exe, and the effect for the
# microphone, dist/hitpad_apo.dll, has to be the one inside it.
# Needs python3 and makensis (NSIS 3). Works on Windows (Git Bash) and, with a path, on Linux.
set -euo pipefail
cd "$(dirname "$0")/.."

profile=dist exe=
for arg in "$@"; do
    case $arg in
    --fast) profile=release ;;
    -*) echo "unknown argument: $arg" >&2; exit 2 ;;
    *) exe=$arg ;;
    esac
done
python=$(command -v python3 || command -v python)
makensis=$(command -v makensis || echo "/c/Program Files (x86)/NSIS/makensis.exe")
version=$(cargo pkgid -p hitpad)
version=${version##*[#@]}
name=hitpad-$version-windows-x64
stage=dist/windows

if [[ -z $exe ]]; then
    # The effect first: it goes into the program.
    scripts/build-apo.sh --check
    HITPAD_APO_DLL=$(cygpath -m "$PWD/dist/hitpad_apo.dll") cargo build --profile "$profile" --locked -p hitpad
    exe=${CARGO_TARGET_DIR:-target}/$profile/hitpad.exe
fi
"$python" -c 'import sys; dll, exe = (open(path, "rb").read() for path in sys.argv[1:]); sys.exit(dll not in exe)' \
    dist/hitpad_apo.dll "$exe" || { echo "$exe has no dist/hitpad_apo.dll inside" >&2; exit 1; }

rm -rf "$stage"
mkdir -p "$stage/hitpad/hitpad-data"
cp "$exe" "$stage/hitpad/hitpad.exe"
# A terminal takes a .com before an .exe: `hitpad` there waits for the answer and gives the exit code.
cp "$(dirname "$exe")/hitpad-console.exe" "$stage/hitpad/hitpad.com"
"$python" scripts/licenses.py "$stage/hitpad/LICENSES.txt" x86_64-pc-windows-msvc
# The Notepad of older Windows knows UTF-8 by its BOM and lines by CRLF.
{ printf '\xef\xbb\xbf'; sed 's/$/\r/' assets/windows/portable.txt; } >"$stage/hitpad/hitpad-data/README.txt"

"$python" scripts/i18n.py windows "$stage/strings.nsh"

rm -f "dist/$name-portable.zip"
(cd "$stage" && "$python" -m zipfile -c "../$name-portable.zip" hitpad)
"$makensis" -V2 -NOCD -INPUTCHARSET UTF8 "-DVERSION=$version" "-DNUMBERS=${version%%-*}.0" \
    "-DSTAGE=dist\\windows\\hitpad" "-DSTRINGS=dist\\windows\\strings.nsh" "-DOUT=dist/$name-setup.exe" \
    assets/windows/setup.nsi
rm -rf "$stage"
echo "dist/$name-portable.zip"
echo "dist/$name-setup.exe"
