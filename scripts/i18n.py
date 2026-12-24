#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""hitpad translations. Strings live in the code in English, translations in crates/app/lang.

    scripts/i18n.py                 check all languages, an error fails CI
    scripts/i18n.py update          collect strings from the code and update the .po files
    scripts/i18n.py new cs Čeština  add a new language
    scripts/i18n.py linux FILE      the hitpad.desktop shortcut in all languages
    scripts/i18n.py macos DIR       Info.plist and *.lproj in all languages (DIR: Contents)
    scripts/i18n.py windows FILE    installer strings for NSIS

Where the strings come from: @tr in crates/app/ui, the Linux shortcut, the macOS microphone
prompt and the Windows installer. A hint for the translator goes on the line above: // i18n: …
"""

import plistlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LANG = ROOT / "crates/app/lang"
UI = ROOT / "crates/app/ui"
DESKTOP = ROOT / "assets/linux/hitpad.desktop"
PLIST = ROOT / "assets/macos/Info.plist"
SETUP = ROOT / "assets/windows/setup.nsi"

ONE = "nplurals=1; plural=0;"
TWO = "nplurals=2; plural=(n != 1);"
FRENCH = "nplurals=2; plural=(n > 1);"
EAST_SLAVIC = (
    "nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);"
)
POLISH = "nplurals=3; plural=(n==1 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);"
CZECH = "nplurals=3; plural=(n==1 ? 0 : n>=2 && n<=4 ? 1 : 2);"

# Plural forms; for other languages `new` sets TWO and asks to check.
PLURALS = {
    **dict.fromkeys(["id", "ja", "ko", "ms", "th", "vi", "zh_CN", "zh_TW"], ONE),
    **dict.fromkeys(["bg", "da", "de", "el", "es", "fi", "hu", "it", "nb", "nl", "pt", "sv", "tr"], TWO),
    **dict.fromkeys(["fr", "pt_BR", "hy"], FRENCH),
    **dict.fromkeys(["be", "ru", "uk", "sr", "hr", "bs"], EAST_SLAVIC),
    **dict.fromkeys(["cs", "sk"], CZECH),
    "pl": POLISH,
}
# Language names in NSIS. A language not listed here gets an English installer.
NSIS = {
    "be": "Belarusian", "bg": "Bulgarian", "cs": "Czech", "da": "Danish", "de": "German", "el": "Greek",
    "es": "Spanish", "fi": "Finnish", "fr": "French", "hr": "Croatian", "hu": "Hungarian", "id": "Indonesian",
    "it": "Italian", "ja": "Japanese", "ko": "Korean", "lt": "Lithuanian", "lv": "Latvian", "nb": "Norwegian",
    "nl": "Dutch", "pl": "Polish", "pt": "Portuguese", "pt_BR": "PortugueseBR", "ro": "Romanian",
    "ru": "Russian", "sk": "Slovak", "sr": "Serbian", "sv": "Swedish", "th": "Thai", "tr": "Turkish",
    "uk": "Ukrainian", "vi": "Vietnamese", "zh_CN": "SimpChinese", "zh_TW": "TradChinese",
}
APPLE = {"zh_CN": "zh-Hans", "zh_TW": "zh-Hant"}
# These words must not be translated.
NAMES = ["hitpad", "Discord", "VB-CABLE", "Hitpad Microphone"]


class Entry:
    def __init__(self, context, text, plural=None):
        self.context, self.text, self.plural = context, text, plural
        self.hints, self.files, self.forms = [], [], []

    @property
    def key(self):
        return self.context, self.text, self.plural


def write(file, text):
    """The same line ending on all systems, or git sees a change in every line."""
    with open(file, "w", encoding="utf-8", newline="\n") as out:
        out.write(text)


# ---- Strings from the code ----

STRING = r'"((?:[^"\\]|\\.)*)"'
TR = re.compile(rf"@tr\(\s*(?:{STRING}\s*=>\s*)?{STRING}(?:\s*\|\s*{STRING}\s*%)?", re.S)


def unescape(text):
    return re.sub(r"\\(.)", lambda m: {"n": "\n", "t": "\t"}.get(m[1], m[1]), text)


def escape(text):
    return text.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t")


def hint_above(text, at, mark):
    """The “// i18n: …” lines right above the line where `at` is."""
    lines = text[:at].split("\n")[:-1]
    found = []
    while lines and (m := re.match(rf"\s*{mark}\s*i18n:\s*(.+?)\s*$", lines[-1])):
        found.insert(0, m[1])
        lines.pop()
    return " ".join(found)


def collect():
    entries = {}

    def add(file, context, text, plural=None, hint=""):
        entry = entries.setdefault((context, text, plural), Entry(context, text, plural))
        name = file.relative_to(UI if UI in file.parents else ROOT).as_posix()
        if name not in entry.files:
            entry.files.append(name)
        if hint and hint not in entry.hints:
            entry.hints.append(hint)

    for file in sorted(UI.rglob("*.slint")):
        source = file.read_text("utf-8")
        found = 0
        for m in TR.finditer(source):
            line = source[source.rfind("\n", 0, m.start()) + 1 : m.start()]
            if line.lstrip().startswith("//"):
                continue
            context, text, plural = (unescape(g) if g is not None else None for g in m.groups())
            add(file, context, text, plural, hint_above(source, m.start(), "//"))
            found += 1
        code = re.sub(r"^\s*//.*$", "", source, flags=re.M)
        if found != code.count("@tr("):
            sys.exit(f"{file}: could not parse {code.count('@tr(') - found} of the @tr")

    for key, value in re.findall(r"^(GenericName|Comment)=(.+)$", DESKTOP.read_text("utf-8"), re.M):
        hint = {"GenericName": "What kind of program it is", "Comment": "One line about the program"}[key]
        add(DESKTOP, "app menu, Linux", value, hint=hint)
    add(PLIST, "macOS asks for the microphone", plistlib.loads(PLIST.read_bytes())["NSMicrophoneUsageDescription"])
    source = SETUP.read_text("utf-8")
    for m in re.finditer(r'^!insertmacro TEXT (\w+) "(.*)"$', source, re.M):
        add(SETUP, "installer, Windows", m[2], hint=hint_above(source, m.start(), ";"))
    return entries


# ---- .po files ----


def read_po(file):
    """The header and the entries by key."""
    entries, header = {}, ""
    entry, field = None, None

    def close():
        nonlocal header
        if entry is None or "msgid" not in entry:
            return
        if entry["msgid"] == "" and "msgctxt" not in entry:
            header = entry.get("msgstr", "")
            return
        e = Entry(entry.get("msgctxt"), entry["msgid"], entry.get("msgid_plural"))
        if e.plural is None:
            e.forms = [entry.get("msgstr", "")]
        else:
            e.forms = [v for k, v in sorted(entry.items()) if k.startswith("msgstr[")]
        if e.key in entries:
            sys.exit(f"{file}: “{e.text}” is there twice")
        entries[e.key] = e

    for number, line in enumerate(file.read_text("utf-8").splitlines(), 1):
        line = line.strip()
        if m := re.fullmatch(r'(msgctxt|msgid|msgid_plural|msgstr(?:\[\d\])?)\s+"(.*)"', line):
            starts = m[1] == "msgctxt" or (m[1] == "msgid" and field != "msgctxt")
            if starts:
                close()
                entry = {}
            field = m[1]
            entry[field] = unescape(m[2])
        elif m := re.fullmatch(r'"(.*)"', line):
            entry[field] += unescape(m[1])
        elif line and not line.startswith("#"):
            sys.exit(f"{file}:{number}: cannot read this line: {line}")
    close()
    return header, entries


def write_po(file, header, entries):
    out = ['msgid ""', 'msgstr ""']
    out += [f'"{escape(line)}\\n"' for line in header.rstrip("\n").split("\n")]
    for e in entries:
        out.append("")
        out += [f"#. {hint}" for hint in e.hints]
        out += [f"#: {name}" for name in e.files]
        if e.context is not None:
            out.append(f'msgctxt "{escape(e.context)}"')
        out.append(f'msgid "{escape(e.text)}"')
        if e.plural is None:
            out.append(f'msgstr "{escape(e.forms[0])}"')
        else:
            out.append(f'msgid_plural "{escape(e.plural)}"')
            out += [f'msgstr[{i}] "{escape(form)}"' for i, form in enumerate(e.forms)]
    file.parent.mkdir(parents=True, exist_ok=True)
    write(file, "\n".join(out) + "\n")


def field(header, name):
    m = re.search(rf"^{name}:\s*(.*)$", header, re.M)
    return m[1].strip() if m else ""


def plural_count(header):
    m = re.search(r"nplurals\s*=\s*(\d)", header)
    return int(m[1]) if m else 0


def languages():
    return {file.parent.parent.name: file for file in sorted(LANG.glob("*/LC_MESSAGES/hitpad.po"))}


# ---- Commands ----


def merge(file, header, old):
    """Entries from the code with translations from `old`; what is not in the code is dropped."""
    fresh = collect()
    for key, e in fresh.items():
        blank = [""] * (1 if e.plural is None else plural_count(header))
        e.forms = old[key].forms if key in old else blank
    write_po(file, header, fresh.values())
    empty = sum(not all(e.forms) for e in fresh.values())
    print(
        f"{file.relative_to(ROOT)}: strings {len(fresh)}, untranslated {empty}, "
        f"removed {len(old.keys() - fresh.keys())}"
    )


def update():
    for file in languages().values():
        header, old = read_po(file)
        merge(file, header, old)


def new(code, name):
    file = LANG / code / "LC_MESSAGES/hitpad.po"
    if file.exists():
        sys.exit(f"{file} already exists")
    header = (
        f"Language: {code}\nX-Language-Name: {name}\nMIME-Version: 1.0\n"
        "Content-Type: text/plain; charset=UTF-8\nContent-Transfer-Encoding: 8bit\n"
        f"Plural-Forms: {PLURALS.get(code, TWO)}\n"
    )
    merge(file, header, {})
    if code not in PLURALS:
        print("Check Plural-Forms: two forms were put in, as in English.")
    if code not in NSIS:
        print("To translate the Windows installer too, add the language to NSIS in scripts/i18n.py.")


def marks(text):
    return sorted(re.findall(r"\{\w*\}|\$\{\w+\}|\$[A-Z]+", text))


def problems(e, count):
    if len(e.forms) != (1 if e.plural is None else count):
        yield f"{len(e.forms)} plural forms, {count} needed"
    if not all(e.forms):
        yield "not translated"
        return
    for form in e.forms:
        want, have = marks(e.text), marks(form)
        # The form for one item may leave the number out.
        if e.plural and "{n}" not in have:
            want = [mark for mark in want if mark != "{n}"]
        if want != have:
            yield f"placeholders {' '.join(have) or 'are gone'} instead of {' '.join(want) or 'none'}: “{form}”"
        for name in NAMES:
            if len(re.findall(rf"\b{name}\b", e.text)) > len(re.findall(rf"{name}", form)):
                yield f"the name {name} is gone: “{form}”"
        if form != form.strip() or "  " in form:
            yield f"extra spaces: “{form}”"
        if (e.text[-1] == "…") != (form[-1] == "…"):
            yield f"the ellipsis at the end does not match the English: “{form}”"


def check():
    fresh, bad = collect(), 0
    for code, file in languages().items():
        header, have = read_po(file)
        found = [f"no field {name}" for name in ["X-Language-Name", "Plural-Forms"] if not field(header, name)]
        if field(header, "Language") != code:
            found.append(f"Language: {field(header, 'Language')}, but the folder is {code}")
        found += [f"[{e.context or ''}] {e.text}: not in the file" for key, e in fresh.items() if key not in have]
        found += [f"[{e.context or ''}] {e.text}: not in the code" for key, e in have.items() if key not in fresh]
        for key, e in have.items():
            if key in fresh:
                found += [f"[{e.context or ''}] {e.text}: {what}" for what in problems(e, plural_count(header))]
        for what in found:
            print(f"{code}: {what}")
        bad += len(found)
    if bad:
        sys.exit(f"Errors: {bad}. scripts/i18n.py update adds new strings and drops removed ones")
    print(f"Languages: {len(languages()) + 1}, strings: {len(fresh)}")


def translated():
    """A language code and a function “translation of a string, or None”."""
    for code, file in languages().items():
        _, entries = read_po(file)

        def translate(context, text, entries=entries):
            e = entries.get((context, text, None))
            return e.forms[0] if e and e.forms[0] else None

        yield code, translate


def linux(out):
    langs = list(translated())

    def with_translations(m):
        rows = [m[0]]
        rows += [f"{m[1]}[{code}]={t}" for code, tr in langs if (t := tr("app menu, Linux", m[2]))]
        return "\n".join(rows)

    text = re.sub(r"^(GenericName|Comment)=(.+)$", with_translations, DESKTOP.read_text("utf-8"), flags=re.M)
    write(out, text)


def macos(out):
    out = Path(out)
    plist = plistlib.loads(PLIST.read_bytes())
    ask = plist["NSMicrophoneUsageDescription"]
    codes = ["en"]
    for code, tr in translated():
        if text := tr("macOS asks for the microphone", ask):
            code = APPLE.get(code, code.replace("_", "-"))
            codes.append(code)
            folder = out / f"Resources/{code}.lproj"
            folder.mkdir(parents=True, exist_ok=True)
            write(folder / "InfoPlist.strings", f'NSMicrophoneUsageDescription = "{escape(text)}";\n')
    # Without its own folder macOS thinks there is no English translation.
    (out / "Resources/en.lproj").mkdir(parents=True, exist_ok=True)
    plist["CFBundleLocalizations"] = codes
    (out / "Info.plist").write_bytes(plistlib.dumps(plist, sort_keys=False))


def windows(out):
    texts = re.findall(r'^!insertmacro TEXT (\w+) "(.*)"$', SETUP.read_text("utf-8"), re.M)
    # The first language goes to those whose language is not in the list.
    rows = ['!insertmacro MUI_LANGUAGE "English"']
    for code, tr in translated():
        if code not in NSIS:
            continue
        rows.append(f'!insertmacro MUI_LANGUAGE "{NSIS[code]}"')
        for name, text in texts:
            shown = (tr("installer, Windows", text) or text).replace('"', '$\\"')
            rows.append(f'LangString {name} ${{LANG_{NSIS[code].upper()}}} "{shown}"')
    write(out, "\n".join(rows) + "\n")


def main():
    commands = {"check": check, "update": update, "new": new, "linux": linux, "macos": macos, "windows": windows}
    name, *args = sys.argv[1:] or ["check"]
    if name not in commands or commands[name].__code__.co_argcount != len(args):
        sys.exit(__doc__)
    commands[name](*args)


if __name__ == "__main__":
    main()
