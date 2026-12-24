#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Builds dist/hitpad.app together with the virtual microphone driver.
#   scripts/bundle-macos.sh [--universal] [--dmg] [--fast]
# --fast: release profile instead of dist, to skip the wait for full LTO.
# HITPAD_SIGN_IDENTITY: a Developer ID certificate; without it the signature is local (ad-hoc).
# HITPAD_NOTARY: how notarytool signs in, "--keychain-profile NAME" or "--key FILE --key-id ID
# --issuer ID". With it Apple checks the app and the image, and macOS opens them without a warning.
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

[ -z "${HITPAD_NOTARY:-}" ] || [ -n "${HITPAD_SIGN_IDENTITY:-}" ] ||
    { echo "Apple checks only what is signed: set HITPAD_SIGN_IDENTITY" >&2; exit 2; }
read -ra notary <<<"${HITPAD_NOTARY:-}"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

export MACOSX_DEPLOYMENT_TARGET=11.0
# The strip of rustc breaks files for dyld of new macOS, use the system one (see build-driver.sh).
export CARGO_PROFILE_DIST_STRIP=none CARGO_PROFILE_RELEASE_STRIP=none

# The driver goes first: its sums are built into the program, so it will not install another one.
scripts/build-driver.sh --out dist
HITPAD_DRIVER_MANIFEST=$(cat dist/Hitpad.driver.sha256)
export HITPAD_DRIVER_MANIFEST

targets=("$(rustc -vV | sed -n 's/^host: //p')")
[ -z "$universal" ] || targets=(aarch64-apple-darwin x86_64-apple-darwin)
slices=()
for target in "${targets[@]}"; do
    cargo build --profile "$profile" --locked -p hitpad --target "$target"
    slice=${CARGO_TARGET_DIR:-target}/$target/$profile/hitpad
    LC_ALL=C grep -qaF "${HITPAD_DRIVER_MANIFEST%%$'\n'*}" "$slice" ||
        { echo "no driver sums in $slice" >&2; exit 1; }
    slices+=("$slice")
done

version=$(cargo pkgid -p hitpad)
version=${version##*[#@]}
app=dist/hitpad.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create "${slices[@]}" -output "$app/Contents/MacOS/hitpad"
strip -x "$app/Contents/MacOS/hitpad" 2>/dev/null
python3 scripts/i18n.py macos "$app/Contents"
sed -i '' -e "s/@VERSION@/$version/" -e "s/@BUILD@/${version%%-*}/" "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
cp assets/icon.icns "$app/Contents/Resources/"
# The icon with glass and light for macOS 26. Older systems take icon.icns.
xcrun actool "$PWD/assets/macos/hitpad.icon" --compile "$PWD/$app/Contents/Resources" --app-icon hitpad \
    --platform macosx --target-device mac --minimum-deployment-target 26.0 \
    --output-partial-info-plist "$stage/icon.plist" >"$stage/icon.log" 2>&1 || true
rm -f "$app/Contents/Resources/hitpad.icns"
[ -f "$app/Contents/Resources/Assets.car" ] ||
    echo "no icon for macOS 26: actool of Xcode 26 or later is needed" >&2
cp -R dist/Hitpad.driver "$app/Contents/Resources/"
python3 scripts/licenses.py "$app/Contents/Resources/LICENSES.txt" "${targets[0]}"

sign=(codesign --force --sign "${HITPAD_SIGN_IDENTITY:--}" --entitlements assets/macos/entitlements.plist)
if [ -n "${HITPAD_SIGN_IDENTITY:-}" ]; then sign+=(--options runtime --timestamp); else sign+=(--timestamp=none); fi
"${sign[@]}" "$app"
codesign --verify --strict "$app"
(cd "$app/Contents/Resources/Hitpad.driver" && shasum -a 256 -c - >/dev/null) <<<"$HITPAD_DRIVER_MANIFEST"
"$app/Contents/MacOS/hitpad" version
du -sh "$app"

# What Apple says stays with the file, so the first start needs no network.
notarize() {
    xcrun notarytool submit "$1" "${notary[@]}" --wait
    xcrun stapler staple "$2"
}
if [ ${#notary[@]} -gt 0 ]; then
    ditto -c -k --keepParent "$app" "$stage/app.zip"
    notarize "$stage/app.zip" "$app"
fi

if [ -n "$dmg" ]; then
    # The window of the image is made by scripts/dmg.py. It finds its picture by the name of the volume.
    volume=$stage/volume image=dist/hitpad-$version.dmg
    mkdir -p "$volume/.background"
    ditto "$app" "$volume/hitpad.app"
    ln -s /Applications "$volume/Applications"
    cp assets/macos/dmg/background.tiff "$volume/.background/"
    cp assets/macos/dmg/DS_Store "$volume/.DS_Store"
    hdiutil create -quiet -ov -volname hitpad -fs HFS+ -srcfolder "$volume" -format ULMO "$image"
    [ -z "${HITPAD_SIGN_IDENTITY:-}" ] || codesign --sign "$HITPAD_SIGN_IDENTITY" --timestamp "$image"
    [ ${#notary[@]} -eq 0 ] || notarize "$image" "$image"
    du -h "$image"
fi
