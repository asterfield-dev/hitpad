#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Fills in packaging/ for a release: kvak.rb for Homebrew and kvak.json for Scoop.
#   scripts/packages.sh <folder with the files of the release> <version> <folder for the result>
set -euo pipefail
cd "$(dirname "$0")/.."
files=$1 version=$2 out=$3

sum() {
    if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d ' ' -f 1
}
dmg=$(sum "$files/kvak-$version.dmg")
zip=$(sum "$files/kvak-$version-windows-x64-portable.zip")
for name in kvak.rb kvak.json; do
    sed -e "s/@VERSION@/$version/g" -e "s/@DMG@/$dmg/" -e "s/@ZIP@/$zip/" "packaging/$name" >"$out/$name"
done
