#!/bin/bash
# Из готового kvak.exe делает портативный zip и установщик:
#   scripts/bundle-windows.sh [путь к kvak.exe]
# По умолчанию берёт то, что собрал `cargo build --profile dist -p kvak`.
# Рядом с ним должен лежать kvak-console.exe, его собирает та же команда.
# Нужны python3 и makensis (NSIS 3); работает на Windows (Git Bash) и на Linux.
set -euo pipefail
cd "$(dirname "$0")/.."

exe=${1:-${CARGO_TARGET_DIR:-target}/dist/kvak.exe}
python=$(command -v python3 || command -v python)
makensis=$(command -v makensis || echo "/c/Program Files (x86)/NSIS/makensis.exe")
version=$(cargo pkgid -p kvak)
version=${version##*[#@]}
name=kvak-$version-windows-x64
stage=dist/windows

rm -rf "$stage"
mkdir -p "$stage/kvak/kvak-data"
cp "$exe" "$stage/kvak/kvak.exe"
# Терминал берёт .com раньше .exe: `kvak` в нём ждёт ответа и отдаёт код выхода.
cp "$(dirname "$exe")/kvak-console.exe" "$stage/kvak/kvak.com"
"$python" scripts/licenses.py "$stage/kvak/LICENSES.txt" x86_64-pc-windows-msvc
# Блокнот старых сборок Windows узнаёт UTF-8 по BOM, а строки по CRLF.
{ printf '\xef\xbb\xbf'; sed 's/$/\r/' assets/windows/portable.txt; } >"$stage/kvak/kvak-data/README.txt"

"$python" scripts/i18n.py windows "$stage/strings.nsh"

rm -f "dist/$name-portable.zip"
(cd "$stage" && "$python" -m zipfile -c "../$name-portable.zip" kvak)
"$makensis" -V2 -NOCD -INPUTCHARSET UTF8 "-DVERSION=$version" "-DNUMBERS=${version%%-*}.0" \
    "-DSTAGE=dist\\windows\\kvak" "-DSTRINGS=dist\\windows\\strings.nsh" "-DOUT=dist/$name-setup.exe" \
    assets/windows/setup.nsi
rm -rf "$stage"
echo "dist/$name-portable.zip"
echo "dist/$name-setup.exe"
