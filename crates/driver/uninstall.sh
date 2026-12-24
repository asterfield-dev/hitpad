#!/bin/bash
# Удаляет виртуальный микрофон. Звук во всех программах прервётся на пару секунд:
# перезапускается аудиосервер. Вшит в приложение так же, как install.sh. Руками:
#   sudo bash crates/driver/uninstall.sh
#
# Код выхода: 0 готово или драйвера и не было; 1 нет прав; 2 не удалось удалить;
# 3 драйвер удалён, но coreaudiod не вернулся за 10 с, поможет перезагрузка.
set -u
PATH=/usr/bin:/bin:/usr/sbin:/sbin
dest=/Library/Audio/Plug-Ins/HAL/Kvak.driver

fail() {
    echo "$2" >&2
    exit "$1"
}

restart_audio() {
    local old new
    old=$(pgrep -x coreaudiod)
    # launchctl kickstart для coreaudiod запрещён с macOS 14.4, launchd поднимет его сам.
    killall coreaudiod 2>/dev/null
    SECONDS=0
    while [ $SECONDS -lt 10 ]; do
        new=$(pgrep -x coreaudiod)
        [ -n "$new" ] && [ "$new" != "$old" ] && return 0
        # Именно старый процесс: killall мог бы попасть в уже поднявшийся новый.
        [ $SECONDS -lt 5 ] || [ -z "$old" ] || kill -9 "$old" 2>/dev/null
        sleep 0.2
    done
    return 1
}

[ "$(id -u)" = 0 ] || fail 1 "administrator rights are required"
# Незачем обрывать звук, если удалять нечего.
[ -e "$dest" ] || [ -L "$dest" ] || exit 0
rm -rf "$dest" || fail 2 "cannot delete $dest"
restart_audio || fail 3 "the driver is deleted, but the sound server did not restart: restart the computer"
