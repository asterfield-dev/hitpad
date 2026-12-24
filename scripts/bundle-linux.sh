#!/bin/bash
# Собирает dist/kvak-<версия>-linux-<архитектура>.tar.gz: программа, ярлык, значок, установка в ~/.local.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --profile dist --locked -p kvak
version=$(cargo pkgid -p kvak)
version=${version##*[#@]}
name=kvak-$version-linux-$(uname -m)
stage=dist/$name
rm -rf "$stage"
mkdir -p "$stage"
cp "${CARGO_TARGET_DIR:-target}/dist/kvak" assets/linux/install.sh "$stage/"
python3 scripts/i18n.py linux "$stage/kvak.desktop"
cp assets/icon.png "$stage/kvak.png"
python3 scripts/licenses.py "$stage/LICENSES.txt"
tar -C dist -czf "dist/$name.tar.gz" "$name"
rm -rf "$stage"
echo "dist/$name.tar.gz"
