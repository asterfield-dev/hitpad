# Translating

hitpad speaks 16 languages: English, which is in the code, and the files in
`crates/app/lang/<code>/LC_MESSAGES/hitpad.po`. They are built into the program. At start it
takes the language chosen in the settings, else the first one of the system's list that it
knows, else English.

Everything here needs Python 3 and nothing else.

## Correct a translation

Edit `msgstr` in the `.po` file of the language, with any editor or Poedit, then check it:

```sh
scripts/i18n.py
```

The check says what is missing or left over, whether every `{}` is in its place, and
whether a name that stays as it is (hitpad, Discord, VB-CABLE, Hitpad Microphone) was
translated. CI runs the same.

To see it in the program: `cargo run --release`, then **Settings → Look → Language**.

## Add a language

```sh
scripts/i18n.py new cs Čeština
```

1. The first argument is the code of the language, the second its name in the language
   itself. The script makes `crates/app/lang/cs/LC_MESSAGES/hitpad.po`.
2. It says so if it does not know the plural forms of the language or its name in the
   Windows installer. Both are tables at the top of `scripts/i18n.py`.
3. Fill in every `msgstr` and run `scripts/i18n.py`.

No code has to change: the next build puts the language into the settings. The same file
also translates the menu entry on Linux, the question about the microphone on macOS and
the installer on Windows.

Languages written from right to left are not supported yet, because Slint cannot mirror
the window.

## Write a string in the code

```slint
// i18n: {} is the name of the group.
text: @tr("title of a dialog" => "Delete {}?", name);
```

- The English text is the key. A context before `=>` tells apart words that are the same in
  English and different elsewhere ("Pause" the command and "Pause" the mode).
- The line `// i18n:` above goes to the translators. Write one when the string alone does
  not say what it means.
- After adding, changing or removing a string run `scripts/i18n.py update`. It rewrites all
  `.po` files, and a new string stays without a translation in each until somebody writes
  it. The check fails on such strings, so a change is finished when all languages have them.
- Text for people belongs in `.slint`. Errors of the other crates come to the window as an
  `enum`, and the window has the words.
