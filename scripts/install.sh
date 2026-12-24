#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# Installs hitpad on macOS and Linux, or updates it:
#
#   curl -fsSL https://raw.githubusercontent.com/asterfield-dev/hitpad/main/scripts/install.sh | sh
#
# Takes the newest release from GitHub, compares the file with the SHA256SUMS of that release,
# and puts the program into Applications on macOS or into ~/.local on Linux. It needs no
# administrator rights. A hitpad that runs is closed and started again. Until everything is
# downloaded and compared nothing on the computer changes.
#
# HITPAD_VERSION=0.1.0 takes that version. NO_COLOR=1 leaves out the picture. HITPAD_RELEASES
# replaces the address of the releases, for tests.
set -eu

releases=${HITPAD_RELEASES:-https://github.com/asterfield-dev/hitpad/releases}
api=https://api.github.com/repos/asterfield-dev/hitpad/releases

# The last line of the script calls it, so half of a script that did not arrive in full does nothing.
main() {
    volume='' stage='' painter='' tmp=''
    trap clean EXIT
    trap 'exit 130' INT TERM HUP
    command -v curl >/dev/null || fail "curl is needed"
    system=$(uname -s) machine=$(uname -m)
    case $system-$machine in
    Darwin-*) ;;
    Linux-x86_64) command -v tar >/dev/null || fail "tar is needed" ;;
    *) fail "there is no build for $system on $machine, the README says how to build it" ;;
    esac
    version=${HITPAD_VERSION:-$(newest)}
    version=${version#v}
    [ -n "$version" ] || fail "GitHub names no release"
    file=hitpad-$version.dmg
    [ "$system" = Darwin ] || file=hitpad-$version-linux-$machine.tar.gz

    tmp=$(mktemp -d)
    : >"$tmp/steps"
    : >"$tmp/why"
    if picture; then
        paint &
        painter=$!
    fi
    begin "Downloading"
    # Not --retry: with it curl 8.14, which macOS has, calls a missing file a success.
    curl -fsSL -o "$tmp/SHA256SUMS" "$releases/download/v$version/SHA256SUMS" 2>"$tmp/why" ||
        fail "there is no release $version"
    size=$(curl -fsSLI "$releases/download/v$version/$file" 2>/dev/null |
        tr -d '\r' | awk 'tolower($1) == "content-length:" { size = $2 } END { print size }')
    echo "= $size" >>"$tmp/steps"
    curl -fsSL -o "$tmp/$file" "$releases/download/v$version/$file" 2>"$tmp/why" ||
        fail "$file did not download"
    end "$(wc -c <"$tmp/$file" | awk '{ printf "%.1f", $1 / 1000000 }') MB downloaded"

    begin "Comparing"
    want=$(awk -v file="$file" '$2 == file || $2 == "*" file { print $1 }' "$tmp/SHA256SUMS")
    [ -n "$want" ] && [ "$(sum "$tmp/$file")" = "$want" ] ||
        fail "$file does not match SHA256SUMS of the release"
    end "Matches the release"

    begin "Installing"
    if [ "$system" = Darwin ]; then macos; else linux; fi
}

macos() {
    # Without administrator rights there is the folder of one's own.
    place=/Applications
    [ -w "$place" ] || place=$HOME/Applications
    [ ! -d "$HOME/Applications/hitpad.app" ] || [ -d "$place/hitpad.app" ] || place=$HOME/Applications
    app=$place/hitpad.app
    if [ -e "$app" ] && ! grep -q dev.asterfield.hitpad "$app/Contents/Info.plist" 2>/dev/null; then
        fail "$app is another program"
    fi
    volume=$tmp/volume
    hdiutil attach -quiet -nobrowse -readonly -noautoopen -mountpoint "$volume" "$tmp/$file" 2>"$tmp/why" ||
        fail "the disk image does not open"
    # Next to its place: from there a rename puts it in at once or not at all.
    stage=$place/.hitpad-$$
    { mkdir -p "$stage" && ditto "$volume/hitpad.app" "$stage/hitpad.app"; } 2>"$tmp/why" ||
        fail "cannot write to $place"
    codesign --verify --strict "$stage/hitpad.app" 2>"$tmp/why" || fail "the program is damaged"
    quit "$app/Contents/MacOS/hitpad" || true
    [ ! -e "$app" ] || mv "$app" "$stage/old.app"
    mv "$stage/hitpad.app" "$app" || { mv "$stage/old.app" "$app"; fail "cannot write to $place"; }
    end "In Applications"
    # The command, where there is a folder for such things.
    case :$PATH: in
    *":$HOME/.local/bin:"*)
        link=$HOME/.local/bin/hitpad
        if [ -L "$link" ] || [ ! -e "$link" ]; then
            mkdir -p "${link%/*}" && ln -sfn "$app/Contents/MacOS/hitpad" "$link"
        fi
        ;;
    esac
    finish .
    say "hitpad opens by itself. Its first page sets up the microphone."
    open "$app"
}

linux() {
    tar -xzf "$tmp/$file" -C "$tmp" 2>"$tmp/why" || fail "the archive does not open"
    program=$HOME/.local/bin/hitpad
    ran=
    ! quit "$program" || ran=1
    "$tmp/hitpad-$version-linux-$machine/install.sh" >/dev/null 2>"$tmp/why" ||
        fail "cannot write to $HOME/.local"
    end "In ~/.local/bin"
    finish .
    if [ -n "$ran" ]; then
        # Any command starts it in the tray.
        "$program" list >/dev/null || true
        say "hitpad runs again."
    else
        say "Start hitpad from the menu of programs, or type hitpad."
    fi
    command -v pactl >/dev/null || say "It needs pactl: install pulseaudio-utils, on Arch libpulse."
    case :$PATH: in
    *":$HOME/.local/bin:"*) ;;
    *) say "For the command add $HOME/.local/bin to PATH." ;;
    esac
}

# The stable release, and while there is none, the newest pre-release.
newest() {
    page=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$releases/latest" 2>/dev/null) || page=
    case $page in
    */tag/v*) echo "${page##*/tag/v}" ;;
    *) curl -fsSL "$api?per_page=1" | sed -n 's/^ *"tag_name": *"v\([^"]*\)".*/\1/p' ;;
    esac
}

sum() {
    if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d ' ' -f 1
}

# Closes the hitpad that runs. False when none does.
quit() {
    [ -x "$1" ] && "$1" quit >/dev/null 2>&1
}

# What happens goes to a file, and the picture reads it there. Without the picture it is printed.
begin() {
    echo "> $1" >>"$tmp/steps"
    [ -n "$painter" ] || [ "$1" != Downloading ] || echo "Downloading hitpad $version"
}

end() {
    echo "+ $1" >>"$tmp/steps"
    [ -n "$painter" ] || echo "$1"
}

# "." when all went well, "!" when not.
finish() {
    [ -n "$painter" ] || return 0
    echo "$1" >>"$tmp/steps"
    wait "$painter" || true
    painter=
}

say() {
    echo "  $*"
}

fail() {
    finish !
    echo "hitpad: $*" >&2
    [ -z "$tmp" ] || cat "$tmp/why" >&2
    exit 1
}

clean() {
    finish !
    [ -z "$volume" ] || hdiutil detach -quiet -force "$volume" 2>/dev/null || true
    [ -z "$stage" ] || rm -rf "$stage"
    [ -z "$tmp" ] || rm -rf "$tmp"
}

# Whether the terminal has the colors, the letters and the room for the picture.
picture() {
    [ -t 1 ] && [ -z "${NO_COLOR:-}" ] || return 1
    case ${TERM:-dumb} in dumb | linux | vt*) return 1 ;; esac
    [ "$(locale charmap 2>/dev/null)" = UTF-8 ] || return 1
    # shellcheck disable=SC2046 # two numbers
    set -- $(stty size </dev/tty 2>/dev/null)
    [ "${1:-0}" -ge 20 ] && [ "${2:-0}" -ge 66 ]
}

# The mark of hitpad: the bubble fills with what is downloaded, the tiles play meanwhile, and rings
# run from them over the dots. It only draws. All the work is above.
paint() {
    case ${COLORTERM:-} in truecolor | 24bit) deep=1 ;; *) deep=0 ;; esac
    awk -v deep="$deep" -v steps="$tmp/steps" -v file="$tmp/$file" -v version="$version" '
    # 0 is the field, 1 a tile, 2 white. The numbers alone are for terminals with 256 colors.
    function shade(v) {
        if (!deep) return "5;" (v < 0.2 ? 61 : v < 0.7 ? 104 : v < 1.3 ? 146 : v < 1.7 ? 189 : 231)
        if (v < 1) return "2;" int(68 + 94 * v) ";" int(60 + 98 * v) ";" int(176 + 42 * v)
        v = v > 2 ? 1 : v - 1
        return "2;" int(162 + 93 * v) ";" int(158 + 97 * v) ";" int(218 + 37 * v)
    }
    function play(tile) { hits++; at[hits] = lit[tile] = t; from[hits] = tile }
    # The rings of the last hits where they pass this dot.
    function ring(x, y,    i, d, r, v) {
        for (i = hits; i > 0 && i > hits - 4; i--) {
            r = (t - at[i]) * 34
            d = sqrt((x - mid[from[i]]) ^ 2 + 4 * (y - (from[i] < 4 ? 4 : 9)) ^ 2) - r
            if (r < 70 && d > -4 && d < 4) v += (1 - d * d / 16) * (1 - r / 70)
        }
        return v > 1 ? 1 : v + 0
    }
    # The mark in points one column wide and half a row high. -1: not a part of it.
    function mark(x, y,    tile, age, on) {
        x -= 5; y -= 4
        if (x < 0 || x > 27 || y < 0 || y > 25) return -1
        if (y < 8 || x >= 20) {
            if (x % 10 > 7 || y > 17 || y > 7 && y < 10) return -1
            tile = y < 8 ? int(x / 10) + 1 : 4
            age = t - lit[tile]
            return age < 0.5 ? 2 - age * 2 : 1
        }
        if (y < 10 || x > 17 || y > 17 && x >= 26 - y) return -1
        on = x < full * 18
        if ((x, y - 12) in word) return on ? 0 : 2
        return on ? 2 : 0.42
    }
    # Large letters of points on the bubble.
    function spell(text,    i, k, x, points, wide) {
        split("", word)
        for (i = 1; i <= length(text); i++) x += length(font[substr(text, i, 1)]) / 5 + 1
        x = int((19 - x) / 2)
        for (i = 1; i <= length(text); i++) {
            points = font[substr(text, i, 1)]; wide = length(points) / 5
            for (k = 0; k < wide * 5; k++) if (substr(points, k + 1, 1) == "#") word[x + k % wide, int(k / wide)]
            x += wide + 1
        }
    }
    function put(x, y, text, v,    i) {
        for (i = 0; i < 23; i++) { sign[x + i, y] = i < length(text) ? substr(text, i + 1, 1) : " "; ink[x + i, y] = v }
    }
    function row(glyph, text, v) { put(37, 7 + rows, text, v); sign[35, 7 + rows] = glyph; ink[35, 7 + rows] = 2; rows++ }
    function look(    line, now, rest, size, count) {
        rows = 0
        while ((getline line < steps) > 0) {
            rest = substr(line, 3); line = substr(line, 1, 1)
            if (line == "=") total = rest
            else if (line == ">") now = rest
            else if (line == "+") { row("✓", rest, 1.6); now = "" }
            else over = line
        }
        close(steps)
        if (now != "") row(over ? "✕" : int(t * 4) % 2 ? "▪" : "▫", now, over ? 1.6 : 1)
        count = "wc -c <\"" file "\" 2>/dev/null"
        if (total && goal < 1) { count | getline size; close(count); goal = size / total }
        if (rows > 1) goal = 1
        if (goal > 1) goal = 1
    }
    function frame(    x, y, a, b, c, f, g, pen, last, line, all) {
        for (y = 0; y < high; y++) {
            line = "\033[2K  "; last = ""
            for (x = 0; x < across; x++) {
                f = g = ""
                if (y % (high - 1) == 0) {
                    f = 0; b = x == 0 || x == across - 1
                    c = b ? " " : y ? (x == 1 ? "▝" : x == across - 2 ? "▘" : "▀") : (x == 1 ? "▗" : x == across - 2 ? "▖" : "▄")
                } else if (x % (across - 1) == 0 && (y == 1 || y == high - 2)) {
                    f = 0; c = y == 1 ? (x ? "▙" : "▟") : (x ? "▛" : "▜")
                } else if ((x, y) in sign) {
                    g = 0; c = sign[x, y]; f = ink[x, y]
                } else {
                    g = 0; c = " "
                    a = mark(x, 2 * y); b = mark(x, 2 * y + 1)
                    if (a >= 0 || b >= 0) {
                        if (a < 0) a = 0
                        if (b < 0) b = 0
                        g = b
                        if (a != b) { c = "▀"; f = a }
                    } else if (x % 4 == 1 && y % 2 == 0 && x > 1 && !(x > 32 && y > 2 && y < 10)) {
                        a = ring(x, y); c = a > 0.4 ? "•" : "·"; f = 0.3 + 1.7 * a
                    }
                }
                pen = "\033[0" (g == "" ? "" : ";48;" shade(g)) (f == "" ? "" : ";38;" shade(f)) (y == 3 && x > 34 ? ";1m" : "m")
                if (pen != last) line = line pen
                last = pen; line = line c
            }
            all = all line "\033[0m\n"
        }
        # Between the two marks a terminal that knows them shows nothing half done.
        printf "\033[?2026h%s%s\033[?2026l", drawn++ ? "\033[" high "A" : "", all
        fflush()
    }
    # The last picture, the one that stays.
    function stay(    i) { hits = 0; for (i = 1; i < 5; i++) lit[i] = -9; frame() }
    BEGIN {
        across = 62; high = 17
        split("0 ####.##.##.#### 1 .#.##..#..#.### 2 ##...#.#.#..### 3 ##...#.#...###. 4 #.##.####..#..# 5 ####..##...###. 6 .###..####.#### 7 ###..#..#..#..# 8 ####.#####.#### 9 ####.####..###. % #.#..#.#.#..#.# D ##.#.##.##.###. O ####.##.##.#### N #..###.##.###..##..# E ####..##.#..###", part, " ")
        for (i = 1; i in part; i += 2) font[part[i]] = part[i + 1]
        split("9 19 29 29 14", mid, " ")
        split("1 3 2 4 3 1 4 2", beat, " ")
        for (i = 1; i < 6; i++) lit[i] = -9
        put(35, 3, "hitpad", 2); put(35, 4, version, 1)
        due = 0.1
        printf "\033[?25l\n"
        # An end also when the script was killed and tells nothing any more.
        for (n = 0; n < 40000; n++) {
            if (n % 3 == 0) look()
            full += (goal - full) * 0.25
            if (goal == 1 && full > 0.97) full = 1
            if (over == "!") { stay(); break }
            if (over == "." && full == 1) {
                # The end: the tiles in turn, then the bubble.
                if (!since) since = t
                if (played < 4 && t - since >= played * 0.13) play(++played)
                else if (played == 4 && t - since > 0.6) { play(++played); spell("DONE") }
                if (t - since > 1.9) { stay(); break }
            } else if (t >= due) { play(beat[b++ % 8 + 1]); due = t + 0.42 }
            if (played < 5) spell(int(full * 100 + 0.5) "%")
            frame()
            t += 0.05
            system("sleep 0.04")
        }
        printf "\033[?25h\n"
    }' </dev/null
}

main "$@"
