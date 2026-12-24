#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Installs the virtual microphone. The sound of all programs stops for a couple of seconds:
# the audio server restarts.
#
# This text is built into the app and goes whole into `bash -c` with administrator
# rights: a script file could be swapped while the password window is open.
# Arguments: /path/to/Hitpad.driver, then pairs of "SHA-256, file inside the bundle".
# The bundle is not trusted, it lies where the person can write: we take only the
# listed files and check our own copy. By hand, from the root of the repository:
#   sudo bash crates/driver/install.sh dist/Hitpad.driver $(cat dist/Hitpad.driver.sha256)
#
# Exit code: 0 done; 1 no rights or wrong arguments; 2 could not copy or the
# signature is bad; 3 the driver is in place but coreaudiod did not come back within 10 s,
# a reboot helps; 4 the files are not the ones from the build. On 1, 2 and 4 the old
# driver stays in place.
set -u
PATH=/usr/bin:/bin:/usr/sbin:/sbin
hal=/Library/Audio/Plug-Ins/HAL
# The new copy is prepared where nobody but root can reach and where the audio server
# does not look. The volume is the same, so the swap is two renames.
closet=/private/var/root
dest=$hal/Hitpad.driver

fail() {
    echo "$2" >&2
    exit "$1"
}

restart_audio() {
    local old new
    old=$(pgrep -x coreaudiod)
    # launchctl kickstart for coreaudiod is forbidden since macOS 14.4, launchd brings it up itself.
    killall coreaudiod 2>/dev/null
    SECONDS=0
    while [ $SECONDS -lt 10 ]; do
        new=$(pgrep -x coreaudiod)
        [ -n "$new" ] && [ "$new" != "$old" ] && return 0
        # The old process exactly: killall could hit the new one that is already up.
        [ $SECONDS -lt 5 ] || [ -z "$old" ] || kill -9 "$old" 2>/dev/null
        sleep 0.2
    done
    return 1
}

[ $# -ge 3 ] && [ $(($# % 2)) = 1 ] || fail 1 "usage: install.sh Hitpad.driver sha256 file [sha256 file]..."
[ "$(id -u)" = 0 ] || fail 1 "administrator rights are required"
src=$1
shift

umask 022
mkdir -p "$hal" || fail 2 "cannot create $hal"
# Leftovers of installs cut off together with the power.
rm -rf "$closet"/.hitpad-driver.*
stage=$(mktemp -d "$closet/.hitpad-driver.XXXXXX") || fail 2 "cannot create a folder in $closet"
new=$stage/new/Hitpad.driver
old=$stage/old/Hitpad.driver
cleanup() {
    # Interrupted between the two renames: the old driver is better than none.
    [ -e "$dest" ] || [ ! -e "$old" ] || mv "$old" "$dest"
    rm -rf "$stage"
}
trap cleanup EXIT
trap 'exit 2' HUP INT TERM

mkdir -p "$new" "${old%/*}" || fail 2 "cannot create a folder in $closet"
while [ $# -gt 0 ]; do
    # Root creates the files in a closed folder: nobody could open them for writing before
    # the check. Rights, owner and ACL of the source do not get here.
    mkdir -p "$new/$(dirname "$2")" && cat "$src/$2" >"$new/$2" || fail 2 "cannot copy $2"
    sum=$(openssl dgst -sha256 <"$new/$2")
    [ "${sum##* }" = "$1" ] || fail 4 "$2 does not match this build of hitpad"
    shift 2
done
chmod 755 "$new"/Contents/MacOS/* && chown -R root:wheel "$new" || fail 2 "cannot set permissions"
# Apple silicon does not load unsigned code, and instead of a microphone there would be
# an eternal "restart your computer".
codesign --verify --strict "$new" || fail 2 "the driver signature is not valid"

if [ -e "$dest" ] || [ -L "$dest" ]; then
    mv "$dest" "$old" || fail 2 "cannot replace the driver in $hal"
fi
mv "$new" "$dest" || fail 2 "cannot put the driver into $hal"

restart_audio || fail 3 "the driver is installed, but the sound server did not restart: restart the computer"
