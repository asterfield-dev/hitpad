#!/bin/bash
# Builds dist/kvak.app together with the virtual microphone driver.
#   scripts/bundle-macos.sh [--universal] [--dmg] [--fast]
# --fast: release profile instead of dist, to skip the wait for full LTO.
# KVAK_SIGN_IDENTITY: a Developer ID certificate; without it the signature is local (ad-hoc).
set -euo pipefail
cd "$(dirname "$0")/.."

universal= dmg= profile=dist
for arg in "$@"; do
    case $arg in
    --universal) universal=1 ;;
    --dmg) dmg=1 ;;
    --fast) profile=release ;;
    *) echo "unknown argument: $arg" >&2; exit 2 ;;
    esac
done

export MACOSX_DEPLOYMENT_TARGET=11.0
# The strip of rustc breaks files for dyld of new macOS, use the system one (see build-driver.sh).
export CARGO_PROFILE_DIST_STRIP=none CARGO_PROFILE_RELEASE_STRIP=none

# The driver goes first: its sums are built into the program, so it will not install another one.
scripts/build-driver.sh --out dist
KVAK_DRIVER_MANIFEST=$(cat dist/Kvak.driver.sha256)
export KVAK_DRIVER_MANIFEST

targets=("$(rustc -vV | sed -n 's/^host: //p')")
[ -z "$universal" ] || targets=(aarch64-apple-darwin x86_64-apple-darwin)
slices=()
for target in "${targets[@]}"; do
    cargo build --profile "$profile" --locked -p kvak --target "$target"
    slice=${CARGO_TARGET_DIR:-target}/$target/$profile/kvak
    LC_ALL=C grep -qaF "${KVAK_DRIVER_MANIFEST%%$'\n'*}" "$slice" ||
        { echo "no driver sums in $slice" >&2; exit 1; }
    slices+=("$slice")
done

version=$(cargo pkgid -p kvak)
version=${version##*[#@]}
app=dist/kvak.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create "${slices[@]}" -output "$app/Contents/MacOS/kvak"
strip -x "$app/Contents/MacOS/kvak" 2>/dev/null
python3 scripts/i18n.py macos "$app/Contents"
sed -i '' -e "s/@VERSION@/$version/" -e "s/@BUILD@/${version%%-*}/" "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
cp assets/icon.icns "$app/Contents/Resources/"
cp -R dist/Kvak.driver "$app/Contents/Resources/"
python3 scripts/licenses.py "$app/Contents/Resources/LICENSES.txt" "${targets[0]}"

sign=(codesign --force --sign "${KVAK_SIGN_IDENTITY:--}" --entitlements assets/macos/entitlements.plist)
if [ -n "${KVAK_SIGN_IDENTITY:-}" ]; then sign+=(--options runtime --timestamp); else sign+=(--timestamp=none); fi
"${sign[@]}" "$app"
codesign --verify --strict "$app"
(cd "$app/Contents/Resources/Kvak.driver" && shasum -a 256 -c - >/dev/null) <<<"$KVAK_DRIVER_MANIFEST"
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
