#!/bin/bash
# Собирает Kvak.driver, виртуальный микрофон для macOS, и Kvak.driver.sha256 с
# суммами его файлов. Ничего не устанавливает.
#   scripts/build-driver.sh [--out DIR] [--check]
# --out    куда положить бандл, по умолчанию dist
# --check  после сборки прогнать crates/driver/harness на готовом бандле
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/dist"
check=
while [ $# -gt 0 ]; do
    case $1 in
    --out) out=${2:?--out: нужен каталог}; shift 2 ;;
    --check) check=1; shift ;;
    *) echo "неизвестный аргумент: $1" >&2; exit 2 ;;
    esac
done
[ "$(uname)" = Darwin ] || { echo "драйвер собирается только на macOS" >&2; exit 1; }
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$root"

# Свой каталог: cargo не замечает смену MACOSX_DEPLOYMENT_TARGET и подсунул бы старую
# сборку с другой минимальной версией системы.
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-target-driver}/bundle
export MACOSX_DEPLOYMENT_TARGET=11.0
# Strip из rustc (rust-objcopy) кладёт таблицу строк по адресу, не кратному 8, и dyld
# отказывается грузить такой файл: «mis-aligned LINKEDIT string pool». Режем сами.
export CARGO_PROFILE_RELEASE_STRIP=none

slices=()
for arch in arm64:aarch64 x86_64:x86_64; do
    target=${arch#*:}-apple-darwin
    if [ ! -d "$(rustc --print sysroot)/lib/rustlib/$target/lib" ]; then
        rustup target add "$target" || {
            [ "${arch%:*}" != "$(uname -m)" ] || exit 1
            echo "ВНИМАНИЕ: цель $target недоступна, в бандле не будет ${arch%:*}" >&2
            continue
        }
    fi
    cargo build --release --locked -p kvak-driver --target "$target"
    slices+=("$CARGO_TARGET_DIR/$target/release/libkvak_driver.dylib")
done

version=$(cargo pkgid -p kvak-driver)
version=${version##*[#@]}
bundle="$out/Kvak.driver"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS"
lipo -create "${slices[@]}" -output "$bundle/Contents/MacOS/Kvak"
strip -x "$bundle/Contents/MacOS/Kvak" 2>/dev/null
# Иначе в бинарник попадёт путь к каталогу сборки.
install_name_tool -id Kvak "$bundle/Contents/MacOS/Kvak" 2>/dev/null
# В CFBundleVersion допустимы только числа, «-alpha.1» остаётся в короткой версии.
sed -e "s/@VERSION@/$version/" -e "s/@BUILD@/${version%%-*}/" crates/driver/Info.plist >"$bundle/Contents/Info.plist"
plutil -lint -s "$bundle/Contents/Info.plist"
chmod 755 "$bundle/Contents/MacOS/Kvak"
codesign --force --sign "${KVAK_SIGN_IDENTITY:--}" --timestamp=none "$bundle"
codesign --verify --strict "$bundle"
# С этими суммами установщик сверяет свою копию, см. crates/driver/install.sh.
(cd "$bundle" && find Contents -type f | sort | xargs shasum -a 256) >"$bundle.sha256"

exports=$(nm -gUj -arch all "$bundle/Contents/MacOS/Kvak" | grep '^_' | sort -u)
[ "$exports" = _Kvak_Create ] || { echo "лишние символы наружу: $exports" >&2; exit 1; }
# Без этих импортов код не может ни выделить память, ни упасть в панику: плагин живёт
# в процессе аудиосервера, и это условие проще проверять на готовом бинарнике.
if nm -u -arch all "$bundle/Contents/MacOS/Kvak" | grep -E '_(malloc|abort|pthread_.*|_Unwind_.*)$'; then
    echo "в драйвер попал код паники или выделения памяти" >&2
    exit 1
fi
echo "$bundle: версия $version, $(lipo -archs "$bundle/Contents/MacOS/Kvak"), $(stat -f %z "$bundle/Contents/MacOS/Kvak") байт"

[ -n "$check" ] || exit 0
mkdir -p "$CARGO_TARGET_DIR/harness"
work=$(cd "$CARGO_TARGET_DIR/harness" && pwd)
flags=(-std=c11 -O1 -Wall -Wextra -Wno-unused-parameter -Wno-four-char-constants -Wno-nonnull -Werror -framework CoreFoundation)
for arch in $(lipo -archs "$bundle/Contents/MacOS/Kvak"); do
    clang "${flags[@]}" -arch "$arch" crates/driver/harness/harness.c -o "$work/harness-$arch"
    if arch -"$arch" /usr/bin/true 2>/dev/null; then
        echo "== $arch"
        "$work/harness-$arch" "$bundle"
    else
        echo "== $arch: пропущено, эта машина такое не запускает"
    fi
done
# Аудиосервер на Apple silicon сам arm64e и берёт чужой arm64, потому что ядро считает
# его хостом плагинов. Системный perl ядро относит туда же, так что это та же дорога.
if [ "$(uname -m)" = arm64 ] && lipo -archs /usr/bin/perl | grep -q arm64e; then
    clang "${flags[@]}" -DINSIDE_HOST -arch arm64 -dynamiclib crates/driver/harness/harness.c -o "$work/harness.dylib"
    echo "== arm64 внутри системного процесса arm64e"
    KVAK_BUNDLE="$bundle" /usr/bin/perl -MDynaLoader \
        -e 'DynaLoader::dl_load_file($ARGV[0], 0) or die DynaLoader::dl_error()' "$work/harness.dylib"
fi
