#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Builds Hitpad.driver, the virtual microphone for macOS, and Hitpad.driver.sha256 with the sums
# of its files. Installs nothing.
#   scripts/build-driver.sh [--out DIR] [--check]
# --out    where to put the bundle, dist by default
# --check  then run crates/driver/harness on the finished bundle
# HITPAD_SIGN_IDENTITY: a Developer ID certificate; without it the signature is local (ad-hoc).
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/dist"
check=
while [ $# -gt 0 ]; do
    case $1 in
    --out) out=${2:?--out: a folder is needed}; shift 2 ;;
    --check) check=1; shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
[ "$(uname)" = Darwin ] || { echo "the driver builds only on macOS" >&2; exit 1; }
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$root"

# A folder of its own: cargo does not notice a change of MACOSX_DEPLOYMENT_TARGET and would
# slip in an old build with another minimum system version.
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target-driver}/bundle
export MACOSX_DEPLOYMENT_TARGET=11.0
# The strip of rustc (rust-objcopy) puts the string table at an address that is not a multiple
# of 8, and dyld refuses to load such a file: «mis-aligned LINKEDIT string pool». We strip it.
export CARGO_PROFILE_RELEASE_STRIP=none

slices=()
for arch in arm64:aarch64 x86_64:x86_64; do
    target=${arch#*:}-apple-darwin
    if [ ! -d "$(rustc --print sysroot)/lib/rustlib/$target/lib" ]; then
        rustup target add "$target" || {
            [ "${arch%:*}" != "$(uname -m)" ] || exit 1
            echo "WARNING: target $target is not available, the bundle will have no ${arch%:*}" >&2
            continue
        }
    fi
    cargo build --release --locked -p hitpad-driver --target "$target"
    slices+=("$CARGO_TARGET_DIR/$target/release/libhitpad_driver.dylib")
done

version=$(cargo pkgid -p hitpad-driver)
version=${version##*[#@]}
bundle="$out/Hitpad.driver"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS"
lipo -create "${slices[@]}" -output "$bundle/Contents/MacOS/Hitpad"
strip -x "$bundle/Contents/MacOS/Hitpad" 2>/dev/null
# Without this the path of the build folder gets into the binary.
install_name_tool -id Hitpad "$bundle/Contents/MacOS/Hitpad" 2>/dev/null
# CFBundleVersion takes only numbers, «-alpha.1» stays in the short version.
sed -e "s/@VERSION@/$version/" -e "s/@BUILD@/${version%%-*}/" crates/driver/Info.plist >"$bundle/Contents/Info.plist"
plutil -lint -s "$bundle/Contents/Info.plist"
chmod 755 "$bundle/Contents/MacOS/Hitpad"
sign=(codesign --force --sign "${HITPAD_SIGN_IDENTITY:--}")
# Apple checks the driver too when it checks the app, and asks for the same as of a program.
if [ -n "${HITPAD_SIGN_IDENTITY:-}" ]; then sign+=(--options runtime --timestamp); else sign+=(--timestamp=none); fi
"${sign[@]}" "$bundle"
codesign --verify --strict "$bundle"
# The installer compares its copy with these sums, see crates/driver/install.sh.
(cd "$bundle" && find Contents -type f | sort | xargs shasum -a 256) >"$bundle.sha256"

exports=$(nm -gUj -arch all "$bundle/Contents/MacOS/Hitpad" | grep '^_' | sort -u)
[ "$exports" = _Hitpad_Create ] || { echo "extra symbols are exported: $exports" >&2; exit 1; }
# Without these imports the code can neither allocate memory nor panic: the plug-in lives in
# the audio server's process, and this is easiest to check on the finished binary.
if nm -u -arch all "$bundle/Contents/MacOS/Hitpad" | grep -E '_(malloc|abort|pthread_.*|_Unwind_.*)$'; then
    echo "code for a panic or for allocating memory got into the driver" >&2
    exit 1
fi
echo "$bundle: version $version, $(lipo -archs "$bundle/Contents/MacOS/Hitpad"), $(stat -f %z "$bundle/Contents/MacOS/Hitpad") bytes"

[ -n "$check" ] || exit 0
mkdir -p "$CARGO_TARGET_DIR/harness"
work=$(cd "$CARGO_TARGET_DIR/harness" && pwd)
flags=(-std=c11 -O1 -Wall -Wextra -Wno-unused-parameter -Wno-four-char-constants -Wno-nonnull -Werror -framework CoreFoundation)
for arch in $(lipo -archs "$bundle/Contents/MacOS/Hitpad"); do
    clang "${flags[@]}" -arch "$arch" crates/driver/harness/harness.c -o "$work/harness-$arch"
    if arch -"$arch" /usr/bin/true 2>/dev/null; then
        echo "== $arch"
        "$work/harness-$arch" "$bundle"
    else
        echo "== $arch: skipped, this machine does not run it"
    fi
done
# On Apple silicon the audio server is arm64e and takes a foreign arm64 plug-in, because the
# kernel counts it as a plug-in host. The system perl counts too, so this is the same road.
if [ "$(uname -m)" = arm64 ] && lipo -archs /usr/bin/perl | grep -q arm64e; then
    clang "${flags[@]}" -DINSIDE_HOST -arch arm64 -dynamiclib crates/driver/harness/harness.c -o "$work/harness.dylib"
    echo "== arm64 inside an arm64e system process"
    HITPAD_BUNDLE="$bundle" /usr/bin/perl -MDynaLoader \
        -e 'DynaLoader::dl_load_file($ARGV[0], 0) or die DynaLoader::dl_error()' "$work/harness.dylib"
fi
