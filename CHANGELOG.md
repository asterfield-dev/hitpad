# Changelog

All notable hitpad changes are documented here.

The `## <tag>` section of this file *is* the GitHub Release body: the release
workflow copies it verbatim and refuses a tag that has no section. Write it
for whoever has to decide whether to upgrade.

hitpad shows the same text under **Settings → What's new**. GitHub breaks a line where the
file does, so an entry is one long line.

See [`docs/versioning.md`](docs/versioning.md) for what the numbers mean and
[`docs/releases.md`](docs/releases.md) for how a release is published.

## Unreleased

## v0.1.1 - 2026-12-27

Sounds played together, tiles you sort and bind right where they are, the side buttons of the mouse as hotkeys, and real recordings for the starter sounds.

### Added

- **Several sounds at once.** Hold Shift, press the tiles you want, and they start together when you let go.
- **Sounds in your own order.** Take a tile by the handle in its upper right corner and put it between two others, or into a group in the header. A press anywhere else on the tile still plays at once.
- **A new key right on the tile.** Press the key shown on it, then the new one.
- **Unbind the others.** When a hotkey is used more than once, one press leaves it only to the sound or action you are looking at, and Undo gives it back.
- **The side buttons of the mouse as hotkeys.** Press button 4 or 5 where hitpad waits for a key, also with Ctrl, Alt or Shift. The program under the pointer still gets the press.
- **Fades by wheel and by mouse.** Roll the wheel over the number or pull it to the side. A click is still for typing.
- **Betas, if you want them.** Settings → App → Betas lets hitpad update to betas too, not only to releases. It is on in a beta and off in a release until you choose.

### Changed

- **Space always plays in the editor of a sound**, whatever you pressed last. Only in the name it is still a space.
- **The starter sounds are real recordings now.** The air horn, the croak, ba-dum-tss, right, wrong and the sad trombone used to be computed. A library you already have keeps its old ones.
- **A message at the bottom waits** while the pointer is over it.
- **Lists show whole names.** A list of devices grows as wide as its longest name, opens and closes in motion, and starts at the chosen row. Fine tuning of the ducking unfolds the same way.

### Fixed

- **No more line around the mini panel** on macOS and Windows.
- **The arrow of a row that opens** points down while it is closed and up while it is open.
- **A tile fills to the very edge** when its sound ends. The last piece used to be missing, most of all on short sounds.

### Known Limitations

- **A short beta.** v0.1.1-beta.1 was out for one day, so few people and few calls have tried this version yet. If something breaks, [tell us](https://github.com/asterfield-dev/hitpad/issues/new/choose).
- **The side buttons of the mouse are new on Windows and macOS.** They were built for both but so far tried only on Linux. If macOS asks for a permission for them, tell us.
- **On Linux another program can cut hitpad off from D-Bus.** A flaw in zbus, a library under the window and the icon in the tray ([RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724)), lets a program of the same user stop the icon from answering until hitpad starts again. 0.1.0 has it too. The fix comes when Slint moves to the fixed zbus.

## v0.1.1-beta.1 - 2026-12-26

A beta of what comes next: sounds played together, tiles you sort and bind right where they are, the side buttons of the mouse, and real recordings for the starter sounds. Few people and few calls have tried it so far.

### Added

- **Several sounds at once.** Hold Shift, press the tiles you want, and they start together when you let go.
- **Sounds in your own order.** Take a tile by the handle in its upper right corner and put it between two others, or into a group in the header. A press anywhere else on the tile still plays at once.
- **A new key right on the tile.** Press the key shown on it, then the new one.
- **Unbind the others.** When a hotkey is used more than once, one press leaves it only to the sound or action you are looking at, and Undo gives it back.
- **The side buttons of the mouse as hotkeys.** Press button 4 or 5 where hitpad waits for a key, also with Ctrl, Alt or Shift. The program under the pointer still gets the press.
- **Fades by wheel and by mouse.** Roll the wheel over the number or pull it to the side. A click is still for typing.
- **Betas, if you want them.** Settings → App → Betas lets hitpad update to betas too, not only to releases. It is on in a beta and off in a release until you choose.

### Changed

- **Space always plays in the editor of a sound**, whatever you pressed last. Only in the name it is still a space.
- **The starter sounds are real recordings now.** The air horn, the croak, ba-dum-tss, right, wrong and the sad trombone used to be computed. A library you already have keeps its old ones.
- **A message at the bottom waits** while the pointer is over it.
- **Lists show whole names.** A list of devices grows as wide as its longest name, opens and closes in motion, and starts at the chosen row. Fine tuning of the ducking unfolds the same way.

### Fixed

- **No more line around the mini panel** on macOS and Windows.
- **The arrow of a row that opens** points down while it is closed and up while it is open.
- **A tile fills to the very edge** when its sound ends. The last piece used to be missing, most of all on short sounds.

### Known Limitations

- **hitpad 0.1.0 does not offer this beta.** A release looks for releases only. Install the beta from this page by hand; after that the next betas come by themselves, and Settings → App → Betas can stop them.
- **The side buttons of the mouse are new on Windows and macOS.** They were built for both but tried only on Linux so far. If macOS asks for a permission for them, tell us.

## v0.1.0 - 2026-12-25

The first release. Press a tile, and the people in your call hear the sound together with your voice.

### Added

- **One microphone for every call.** Discord, games and OBS hear your voice and your sounds through it. On macOS and Linux choose Hitpad Microphone, on Windows keep your own one: the sounds go straight into it.
- **Every sound equally loud.** A whisper and an air horn come out at the same level. hitpad measures a sound when you add it and leaves the file as it was.
- **The sounds step back while you talk.** They get 12 dB quieter when you speak and come back when you stop. How much and how fast is up to you.
- **Two volumes.** One for your headphones, one for everybody else.
- **An editor for each sound.** Cut it, fade it, loop it, give it a key, and choose what a second press does.
- **Almost any file.** mp3, wav, ogg, opus, flac, m4a, aac, aiff and caf, and the sound of mp4, mov, mkv and webm.
- **Keys that work in a game.** For each sound, for stopping everything, for your microphone and for the window.
- **A mini panel in the menu bar or tray.** Your favorites and both volumes, without the window.
- **A look of your own.** Dark, light or color, or a small theme file that repaints the window as you save it.
- **Commands for scripts and AI agents.** `hitpad play airhorn` does what a press does. Settings → App → AI agents teaches the commands to Claude Code and Codex.
- **Updates that wait for silence.** hitpad looks once a day, and installs a new version only when nobody hears you.
- **16 languages and six sounds to start with.**

### Known Limitations

- **There was no beta.** This is the first version in public, and few calls have heard it so far. If something breaks, [tell us](https://github.com/asterfield-dev/hitpad/issues/new/choose).
- **macOS and Windows warn at the first start.** The files have no paid signature yet. On macOS go to System Settings → Privacy & Security → Open Anyway, on Windows press More info → Run anyway.
- **On macOS an update waits for you.** Press Update now, and macOS may ask for the microphone once more. The missing signature is the reason here too.
- **Discord takes sounds for noise.** Turn its noise suppression off.
- **Wayland hides keys pressed in other windows.** Bind the commands of hitpad to keys in the settings of your desktop.
- **GNOME shows no tray icons by itself.** It needs an extension, such as AppIndicator.
