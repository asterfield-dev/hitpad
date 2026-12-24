#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Writes SIGNATURES, the file by which an installed hitpad knows that an update is from us:
#   UPDATE_KEY=<private key, PEM> scripts/sign-update.sh <folder with the files of a release>
# Every program in the folder gets a line: the signature in hex, two spaces, the name. What is signed is
# the name, a line feed and the content, see crates/platform/src/update/signature.rs.
# HITPAD_UPDATE_KEY takes the place of assets/update.pub, as it does in a build.
# Needs OpenSSL 3. macOS has another one: OPENSSL=/opt/homebrew/opt/openssl@3/bin/openssl.
set -euo pipefail
folder=${1:?folder with the files of a release}
openssl=${OPENSSL:-openssl}
public=${HITPAD_UPDATE_KEY:-$(cat "$(dirname "$0")/../assets/update.pub")}
[ -n "${UPDATE_KEY:-}" ] || { echo "UPDATE_KEY is not set, see docs/releases.md" >&2; exit 1; }

hex() { od -An -v -tx1 | tr -d ' \n'; }

umask 077
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
printf '%s\n' "$UPDATE_KEY" >"$work/key"
unset UPDATE_KEY
# With another key every hitpad out there would refuse the update.
[ "$("$openssl" pkey -in "$work/key" -pubout -outform DER | tail -c 32 | hex)" = "$public" ] ||
    { echo "UPDATE_KEY does not belong to the key in the program" >&2; exit 1; }
: >"$work/SIGNATURES"
for file in "$folder"/hitpad-*; do
    name=${file##*/}
    { printf '%s\n' "$name"; cat "$file"; } >"$work/message"
    "$openssl" pkeyutl -sign -rawin -inkey "$work/key" -in "$work/message" -out "$work/signature"
    printf '%s  %s\n' "$(hex <"$work/signature")" "$name" >>"$work/SIGNATURES"
done
[ -s "$work/SIGNATURES" ] || { echo "there is nothing to sign in $folder" >&2; exit 1; }
(umask 022; cat "$work/SIGNATURES" >"$folder/SIGNATURES")
cat "$folder/SIGNATURES"
