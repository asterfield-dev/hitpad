#!/bin/bash
# Builds dist/kvak.app together with the virtual microphone driver.
#   scripts/bundle-macos.sh [--universal] [--dmg] [--fast]
# --fast: release profile instead of dist, to skip the wait for full LTO.
# KVAK_SIGN_IDENTITY: a Developer ID certificate; without it the signature is local (ad-hoc).
# KVAK_NOTARY: how notarytool signs in, "--keychain-profile NAME" or "--key FILE --key-id ID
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

[ -z "${KVAK_NOTARY:-}" ] || [ -n "${KVAK_SIGN_IDENTITY:-}" ] ||
    { echo "Apple checks only what is signed: set KVAK_SIGN_IDENTITY" >&2; exit 2; }
read -ra notary <<<"${KVAK_NOTARY:-}"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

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
# The icon with glass and light for macOS 26. Older systems take icon.icns.
xcrun actool "$PWD/assets/macos/kvak.icon" --compile "$PWD/$app/Contents/Resources" --app-icon kvak \
    --platform macosx --target-device mac --minimum-deployment-target 26.0 \
    --output-partial-info-plist "$stage/icon.plist" >"$stage/icon.log" 2>&1 || true
rm -f "$app/Contents/Resources/kvak.icns"
[ -f "$app/Contents/Resources/Assets.car" ] ||
    echo "no icon for macOS 26: actool of Xcode 26 or later is needed" >&2
cp -R dist/Kvak.driver "$app/Contents/Resources/"
python3 scripts/licenses.py "$app/Contents/Resources/LICENSES.txt" "${targets[0]}"

sign=(codesign --force --sign "${KVAK_SIGN_IDENTITY:--}" --entitlements assets/macos/entitlements.plist)
if [ -n "${KVAK_SIGN_IDENTITY:-}" ]; then sign+=(--options runtime --timestamp); else sign+=(--timestamp=none); fi
"${sign[@]}" "$app"
codesign --verify --strict "$app"
(cd "$app/Contents/Resources/Kvak.driver" && shasum -a 256 -c - >/dev/null) <<<"$KVAK_DRIVER_MANIFEST"
"$app/Contents/MacOS/kvak" version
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
    volume=$stage/volume image=dist/kvak-$version.dmg
    mkdir -p "$volume/.background"
    ditto "$app" "$volume/kvak.app"
    ln -s /Applications "$volume/Applications"
    cp assets/macos/dmg/background.tiff "$volume/.background/"
    cp assets/macos/dmg/DS_Store "$volume/.DS_Store"
    hdiutil create -quiet -ov -volname kvak -fs HFS+ -srcfolder "$volume" -format ULMO "$image"
    [ -z "${KVAK_SIGN_IDENTITY:-}" ] || codesign --sign "$KVAK_SIGN_IDENTITY" --timestamp "$image"
    [ ${#notary[@]} -eq 0 ] || notarize "$image" "$image"
    du -h "$image"
fi
