#!/bin/bash
# Собирает dist/kvak.app вместе с драйвером виртуального микрофона.
#   scripts/bundle-macos.sh [--universal] [--dmg] [--fast]
# --fast: профиль release вместо dist, чтобы не ждать полный LTO.
# KVAK_SIGN_IDENTITY: сертификат Developer ID; без него подпись локальная (ad-hoc).
set -euo pipefail
cd "$(dirname "$0")/.."

universal= dmg= profile=dist
for arg in "$@"; do
    case $arg in
    --universal) universal=1 ;;
    --dmg) dmg=1 ;;
    --fast) profile=release ;;
    *) echo "неизвестный аргумент: $arg" >&2; exit 2 ;;
    esac
done

export MACOSX_DEPLOYMENT_TARGET=11.0
# Strip из rustc портит файлы для dyld новых macOS, режем системным (см. build-driver.sh).
export CARGO_PROFILE_DIST_STRIP=none CARGO_PROFILE_RELEASE_STRIP=none

targets=("$(rustc -vV | sed -n 's/^host: //p')")
[ -z "$universal" ] || targets=(aarch64-apple-darwin x86_64-apple-darwin)
slices=()
for target in "${targets[@]}"; do
    cargo build --profile "$profile" --locked -p kvak --target "$target"
    slices+=("${CARGO_TARGET_DIR:-target}/$target/$profile/kvak")
done
scripts/build-driver.sh --out dist

version=$(cargo pkgid -p kvak)
version=${version##*[#@]}
app=dist/kvak.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create "${slices[@]}" -output "$app/Contents/MacOS/kvak"
strip -x "$app/Contents/MacOS/kvak" 2>/dev/null
sed -e "s/@VERSION@/$version/" -e "s/@BUILD@/${version%%-*}/" assets/macos/Info.plist >"$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
cp assets/icon.icns "$app/Contents/Resources/"
cp -R assets/macos/ru.lproj "$app/Contents/Resources/"
cp -R dist/Kvak.driver crates/driver/install.sh crates/driver/uninstall.sh "$app/Contents/Resources/"
python3 scripts/licenses.py "$app/Contents/Resources/LICENSES.txt" "${targets[0]}"

sign=(codesign --force --sign "${KVAK_SIGN_IDENTITY:--}" --entitlements assets/macos/entitlements.plist)
if [ -n "${KVAK_SIGN_IDENTITY:-}" ]; then sign+=(--options runtime --timestamp); else sign+=(--timestamp=none); fi
"${sign[@]}" "$app"
codesign --verify --strict "$app"
"$app/Contents/MacOS/kvak" version
du -sh "$app"

if [ -n "$dmg" ]; then
    stage=$(mktemp -d)
    trap 'rm -rf "$stage"' EXIT
    cp -R "$app" "$stage/"
    ln -s /Applications "$stage/Applications"
    hdiutil create -quiet -ov -volname kvak -srcfolder "$stage" -format ULFO "dist/kvak-$version.dmg"
    echo "dist/kvak-$version.dmg"
fi
