#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Builds dist/hitpad-<version>-linux-<arch>.tar.gz: program, shortcut, icon, install to ~/.local.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --profile dist --locked -p hitpad
version=$(cargo pkgid -p hitpad)
version=${version##*[#@]}
name=hitpad-$version-linux-$(uname -m)
stage=dist/$name
rm -rf "$stage"
mkdir -p "$stage"
cp "${CARGO_TARGET_DIR:-target}/dist/hitpad" assets/linux/install.sh "$stage/"
python3 scripts/i18n.py linux "$stage/hitpad.desktop"
cp assets/icon.png "$stage/hitpad.png"
python3 scripts/licenses.py "$stage/LICENSES.txt"
tar -C dist -czf "dist/$name.tar.gz" "$name"
rm -rf "$stage"
echo "dist/$name.tar.gz"
