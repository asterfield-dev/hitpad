#!/bin/bash
# Проверяет zip и установщик из dist: портативный режим, тихая установка,
# обновление поверх запущенной программы, удаление.
#   scripts/check-windows.sh
# Работает на Windows (Git Bash) и под Wine. Ставит kvak текущему пользователю и
# удаляет его, поэтому не запускается там, где kvak уже стоит.
set -euo pipefail
cd "$(dirname "$0")/.."

if command -v cygpath >/dev/null; then
    win() { "$@"; }
    unix() { cygpath -u "$1"; }
    # Иначе Git Bash примет ключи /S и /v за пути.
    export MSYS_NO_PATHCONV=1
else
    win() { wine "$@"; }
    unix() { winepath -u "$1"; }
fi

fail() { echo "ОШИБКА: $*" >&2; exit 1; }
ok() { echo "  есть: $*"; }
# until_ok <секунд> <команда...>
until_ok() {
    local end=$((SECONDS + $1)); shift
    until "$@" >/dev/null 2>&1; do
        ((SECONDS < end)) || return 1
        sleep 0.2
    done
}
folder() { unix "$(win cmd /c "echo %$1%" | tr -d '\r')"; }
reg_value() { win reg query "$1" /v "$2" 2>/dev/null | tr -d '\r' | sed -n 's/.*REG_[A-Z]*  *//p'; }

shopt -s nullglob
zip=(dist/kvak-*-windows-x64-portable.zip) setup=(dist/kvak-*-windows-x64-setup.exe)
[[ ${#zip[@]} == 1 && ${#setup[@]} == 1 ]] || fail "в dist нужен один zip и один установщик"

data=$(folder APPDATA)/kvak
home=$(folder LOCALAPPDATA)/Programs/kvak
menu=$(folder APPDATA)/Microsoft/Windows/"Start Menu"/Programs/kvak.lnk
uninstall='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\kvak'
open_with='HKCU\Software\Classes\Applications\kvak.exe\shell\open\command'
[[ ! -e $data && ! -e $home ]] || fail "kvak здесь уже есть: $data или $home"

tmp=$(mktemp -d)
exe=
cleanup() {
    [[ -z $exe ]] || win "$exe" quit >/dev/null 2>&1 || true
    rm -rf "$tmp"
}
trap cleanup EXIT

echo "Портативная версия"
unzip -q "${zip[0]}" -d "$tmp"
exe=$tmp/kvak/kvak.exe
! grep -aqiE 'vcruntime140|msvcp140|libgcc_s|libstdc|libwinpthread' "$exe" || fail "программе нужны чужие DLL"
win "$exe" --hidden &
until_ok 30 win "$exe" status || fail "программа не отвечает"
[[ -f $tmp/kvak/kvak-data/instance.port ]] || fail "данные не в kvak-data"
[[ ! -e $data ]] || fail "портативная версия пишет в $data"
ok "данные рядом с программой"
# Ответ и код выхода терминал видит только через kvak.com.
com=${exe%.exe}.com
[[ $(win "$com" status --json | tr -d '\r') == {* ]] || fail "kvak.com не отвечает"
! win "$com" play no-such-sound >/dev/null 2>&1 || fail "kvak.com скрывает ошибку"
ok "команды в терминале"
win "$exe" quit
wait $! || fail "программа завершилась с ошибкой"
ok "закрывается по quit"

echo "Установка"
win "${setup[0]}" /S || fail "установщик вернул $?"
exe=$home/kvak.exe
for file in "$exe" "$home/kvak.com" "$home/LICENSES.txt" "$home/uninstall.exe" "$menu"; do
    [[ -f $file ]] || fail "нет $file"
done
version=$(win "$exe" version | tr -d '\r')
[[ $version == "kvak $(reg_value "$uninstall" DisplayVersion)" ]] || fail "версии расходятся: $version"
[[ -n $(win reg query "$open_with" 2>/dev/null) ]] || fail "нет в «Открыть с помощью»"
ok "$version, меню «Пуск», «Открыть с помощью»"

echo "Обновление поверх запущенной программы"
win "$exe" --hidden &
old=$!
until_ok 30 win "$exe" status || fail "программа не отвечает"
win "${setup[0]}" /S || fail "установщик вернул $?"
wait $old || fail "старая программа завершилась с ошибкой"
until_ok 30 win "$exe" status || fail "после обновления программа не запустилась"
ok "старая закрыта, новая работает"

echo "Удаление"
win "$home/uninstall.exe" /S
# Удаляет копия во временной папке, сам uninstall.exe возвращается сразу.
until_ok 30 test ! -e "$home" || fail "осталась $home"
[[ ! -e $menu ]] || fail "остался $menu"
! win reg query "$uninstall" >/dev/null 2>&1 || fail "осталась запись в «Параметрах»"
! win reg query "$open_with" >/dev/null 2>&1 || fail "осталось «Открыть с помощью»"
[[ -f $data/settings.json || -d $data/sounds ]] || fail "тихое удаление стёрло данные"
exe=
rm -rf "$data"
ok "программы нет, звуки и настройки на месте"
