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

### Changed

- **Lists show whole names.** A list of devices grows as wide as its longest name, opens and closes in motion, and starts at the chosen row. Fine tuning of the ducking unfolds the same way.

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
