#!/bin/bash
# Ставит виртуальный микрофон. Приложение запускает его с правами администратора:
#   install.sh /путь/к/Kvak.driver
# Звук во всех программах прервётся на пару секунд: перезапускается аудиосервер.
#
# Код выхода: 0 готово; 1 нет прав или это не Kvak.driver, система не тронута;
# 2 не удалось скопировать или подписать, драйвера в системе нет;
# 3 драйвер на месте, но coreaudiod не вернулся за 10 с, поможет перезагрузка.
set -u
PATH=/usr/bin:/bin:/usr/sbin:/sbin
hal=/Library/Audio/Plug-Ins/HAL
dest=$hal/Kvak.driver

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

[ $# = 1 ] || fail 1 "нужен один аргумент: путь к Kvak.driver"
src=$1
[ "$(id -u)" = 0 ] || fail 1 "нужны права администратора"
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$src/Contents/Info.plist" 2>/dev/null)" = dev.kvak.driver ] &&
    [ -f "$src/Contents/MacOS/Kvak" ] || fail 1 "это не Kvak.driver: $src"
# Иначе удаление старой копии уничтожило бы источник.
[ ! "$src" -ef "$dest" ] || fail 1 "это уже установленный драйвер: $src"

mkdir -p "$hal" || fail 2 "не удалось создать $hal"
rm -rf "$dest"
if ! ditto "$src" "$dest" || ! chown -R root:wheel "$dest" || ! chmod -R u=rwX,go=rX "$dest"; then
    rm -rf "$dest"
    fail 2 "не удалось скопировать драйвер в $hal"
fi
# Метка карантина с загруженного файла помешала бы аудиосерверу открыть драйвер.
xattr -cr "$dest" 2>/dev/null
# Подпись нужна любому коду на Apple silicon. Обычно она переживает копирование.
if ! codesign --verify --strict "$dest" 2>/dev/null &&
    ! codesign --force --sign - --timestamp=none "$dest"; then
    rm -rf "$dest"
    fail 2 "не удалось подписать драйвер"
fi

restart_audio || fail 3 "драйвер установлен, но звук не перезапустился: перезагрузите компьютер"
