#!/bin/bash
# Ставит виртуальный микрофон. Звук во всех программах прервётся на пару секунд:
# перезапускается аудиосервер.
#
# Этот текст вшит в приложение и целиком уходит в `bash -c` с правами
# администратора: файл скрипта можно было бы подменить, пока открыто окно пароля.
# Аргументы: /путь/к/Kvak.driver, затем пары «SHA-256, файл внутри бандла».
# Бандлу доверия нет, он лежит там, где пишет пользователь: берём только
# перечисленные файлы и сверяем уже свою копию. Руками, из корня репозитория:
#   sudo bash crates/driver/install.sh dist/Kvak.driver $(cat dist/Kvak.driver.sha256)
#
# Код выхода: 0 готово; 1 нет прав или не те аргументы; 2 не удалось скопировать
# или подпись негодная; 3 драйвер на месте, но coreaudiod не вернулся за 10 с,
# поможет перезагрузка; 4 файлы не те, что при сборке. При 1, 2 и 4 прежний
# драйвер остаётся на месте.
set -u
PATH=/usr/bin:/bin:/usr/sbin:/sbin
hal=/Library/Audio/Plug-Ins/HAL
# Новая копия готовится там, куда не попасть никому, кроме root, и куда не
# заглядывает аудиосервер. Том тот же, поэтому замена это два переименования.
closet=/private/var/root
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

[ $# -ge 3 ] && [ $(($# % 2)) = 1 ] || fail 1 "usage: install.sh Kvak.driver sha256 file [sha256 file]..."
[ "$(id -u)" = 0 ] || fail 1 "administrator rights are required"
src=$1
shift

umask 022
mkdir -p "$hal" || fail 2 "cannot create $hal"
# Остатки установок, оборванных вместе с питанием.
rm -rf "$closet"/.kvak-driver.*
stage=$(mktemp -d "$closet/.kvak-driver.XXXXXX") || fail 2 "cannot create a folder in $closet"
new=$stage/new/Kvak.driver
old=$stage/old/Kvak.driver
cleanup() {
    # Прервали между двумя переименованиями: прежний драйвер лучше никакого.
    [ -e "$dest" ] || [ ! -e "$old" ] || mv "$old" "$dest"
    rm -rf "$stage"
}
trap cleanup EXIT
trap 'exit 2' HUP INT TERM

mkdir -p "$new" "${old%/*}" || fail 2 "cannot create a folder in $closet"
while [ $# -gt 0 ]; do
    # Файлы создаёт root в закрытой папке: открыть их на запись раньше проверки
    # никто не мог. Права, владелец и ACL источника сюда не попадают.
    mkdir -p "$new/$(dirname "$2")" && cat "$src/$2" >"$new/$2" || fail 2 "cannot copy $2"
    sum=$(openssl dgst -sha256 <"$new/$2")
    [ "${sum##* }" = "$1" ] || fail 4 "$2 does not match this build of kvak"
    shift 2
done
chmod 755 "$new"/Contents/MacOS/* && chown -R root:wheel "$new" || fail 2 "cannot set permissions"
# Неподписанный код Apple silicon не загрузит, и вместо микрофона осталось бы
# вечное «перезагрузите компьютер».
codesign --verify --strict "$new" || fail 2 "the driver signature is not valid"

if [ -e "$dest" ] || [ -L "$dest" ]; then
    mv "$dest" "$old" || fail 2 "cannot replace the driver in $hal"
fi
mv "$new" "$dest" || fail 2 "cannot put the driver into $hal"

restart_audio || fail 3 "the driver is installed, but the sound server did not restart: restart the computer"
