#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Removes the virtual microphone. The sound of all programs stops for a couple of seconds:
# the audio server restarts. It is built into the app the same way as install.sh. By hand:
#   sudo bash crates/driver/uninstall.sh
#
# Exit code: 0 done, or there was no driver; 1 no rights; 2 could not remove;
# 3 the driver is removed but coreaudiod did not come back within 10 s, a reboot helps.
set -u
PATH=/usr/bin:/bin:/usr/sbin:/sbin
dest=/Library/Audio/Plug-Ins/HAL/Hitpad.driver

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

[ "$(id -u)" = 0 ] || fail 1 "administrator rights are required"
# No reason to cut the sound if there is nothing to remove.
[ -e "$dest" ] || [ -L "$dest" ] || exit 0
rm -rf "$dest" || fail 2 "cannot delete $dest"
restart_audio || fail 3 "the driver is deleted, but the sound server did not restart: restart the computer"
