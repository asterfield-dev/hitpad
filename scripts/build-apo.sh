#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Builds hitpad_apo.dll, the effect that adds sounds to a microphone on Windows. Installs nothing.
#   scripts/build-apo.sh [--out DIR] [--check]
# --out    where to put the DLL, dist by default
# --check  then run the harness (crates/apo/examples/harness.rs) on the finished file. Not on
#          Windows it needs Wine
# HITPAD_TARGET  another target than x86_64-pc-windows-msvc on Windows and -gnu elsewhere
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
case $(uname) in
MINGW* | MSYS* | CYGWIN*) target=${HITPAD_TARGET:-x86_64-pc-windows-msvc} run=() ;;
*) target=${HITPAD_TARGET:-x86_64-pc-windows-gnu} run=("${WINE:-wine}") ;;
esac
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$root"

# Everything in one piece, so that what is not used is not there. The names stay in for the check
# below.
CARGO_PROFILE_DIST_STRIP=none cargo build --profile dist --locked -p hitpad-apo --lib --target "$target"
built=${CARGO_TARGET_DIR:-target}/$target/dist
dll="$out/hitpad_apo.dll"
cp "$built/hitpad_apo.dll" "$dll"

# The code runs in the process that carries the sound of every program. It has no panics and no
# memory of its own, and the finished file is the place to see that.
if [[ $target == *-gnu ]]; then
    # The GNU linker leaves all of the standard library in, used or not. So look at the calls: our
    # functions may call each other, the system, and what copies memory or counts a cosine.
    tools=${target%%-*}-w64-mingw32
    calls=$("$tools-objdump" -dC --no-show-raw-insn "$dll" | awk '
        /^[0-9a-f]+ <.*>:$/ { ours = /<(hitpad_apo::|Dll(Main|GetClassObject|CanUnloadNow)>)/; next }
        ours && /(call|jmp) .*<[^+>]*>+$/ { sub(/^[^<]*</, ""); sub(/>$/, ""); print }' | sort -u)
    [ -n "$calls" ] || { echo "cannot read the calls of the DLL" >&2; exit 1; }
    allowed='^(hitpad_(apo|dsp)::.*|mem(cpy|move|set|cmp)|sin|cos|sincos|___chkstk_ms|[A-Z][A-Za-z0-9]+)$'
    if odd=$(grep -vE "$allowed" <<<"$calls"); then
        printf 'the DLL calls what it must not:\n%s\n' "$odd" >&2
        exit 1
    fi
    "$tools-strip" "$dll"
elif grep -aqE 'panicked at|called `(Option|Result)::|index out of bounds|RUST_BACKTRACE' "$dll"; then
    echo "code for a panic got into the DLL" >&2
    exit 1
fi
echo "$dll: $target, $(wc -c <"$dll" | tr -d ' ') bytes"

[ -n "$check" ] || exit 0
cargo build --profile dist --locked -p hitpad-apo --example harness --target "$target"
${run[@]+"${run[@]}"} "$built/examples/harness.exe" "$dll"
