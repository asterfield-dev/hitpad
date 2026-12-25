# Changelog

All notable hitpad changes are documented here.

The `## <tag>` section of this file *is* the GitHub Release body: the release
workflow copies it verbatim and refuses a tag that has no section. Write it
for whoever has to decide whether to upgrade.

See [`docs/versioning.md`](docs/versioning.md) for what the numbers mean and
[`docs/releases.md`](docs/releases.md) for how a release is published.

## Unreleased

The first version, to be tagged `v0.1.0-alpha.1`.

### Added

- **A soundboard for macOS, Windows and Linux.** A press on a tile plays the sound to you
  and, mixed with your voice, to whoever listens to the virtual microphone: Discord, OBS, a
  game.
- **The virtual microphone.** On macOS a driver that comes with hitpad, installed and removed
  from the program. On Linux a device in PipeWire or PulseAudio that is there while hitpad
  runs.
- **Sounds in your own microphone on Windows.** hitpad adds an effect to the microphone you
  already use, so there is nothing to choose in Discord. Without hitpad your voice passes
  unchanged. It takes one question of Windows, and removing it puts everything back. Where the
  effect does not work, on Arm64 for one, there is still VB-CABLE.
- **Your microphone is open only while somebody listens.** On macOS and Linux hitpad opens it when
  a program begins to use the virtual microphone and closes it a minute after the last one has
  left. In the tray it is closed, and a Bluetooth headset keeps its good sound.
- **A window that installs** on macOS and Windows. Start hitpad from the image, or its installer,
  and press the bubble: hitpad goes to its place, or over the version before, and opens from there.
  The tiles around it already play.
- **One line in a terminal installs and updates hitpad** on all three systems, and shows
  how far it is.
- **Updates by themselves.** Once a day hitpad asks GitHub for the number of the newest version. It
  downloads a new one, checks its signature and installs it when nobody hears hitpad: when you
  close it, or in the tray while no sound plays and no program listens. It can also only tell you,
  or not ask at all. The portable version, and a hitpad from a package, only tell.
- **The first page** asks for the microphone and headphones, installs the virtual
  microphone and shows when Discord or another program listens to it. It can add six sounds
  to start with.
- **Even volume.** Sounds are measured in LUFS and played at one loudness, −18 by default.
  "Match my voice" sets it by how loud you speak.
- **Ducking.** The sounds get quieter for the others while you speak, by 6, 12 or 24 dB or
  as you set it. The threshold follows the noise of the room and the echo of speakers, and the
  settings draw live what your voice does to the sounds.
- **Two volumes**, for your headphones and for the others, and "Hear the same as others".
- **The editor.** Trim, fades, volume, a loop, a hotkey, and what a second press does:
  restart, overlap, stop, pause, or play while held. Silence at the edges is cut on import.
- **Import** of mp3, wav, ogg, opus, flac, m4a, aac, aiff and caf, and of the sound of mp4,
  mov, mkv and webm.
- **Groups, favorites and search.** Search also finds a word typed in the wrong keyboard
  layout, English for Russian and the other way.
- **Global hotkeys** for each sound, for stopping everything, the microphone, the ducking,
  the window and the mini panel.
- **The mini panel** at the tray icon, with your favorite sounds, both volumes, the
  microphone and the ducking. It can be pinned above other windows. On macOS and Windows a right
  click on the icon opens it with its menu.
- **Commands** for all that the window does: play, add and cut sounds, groups, every setting,
  themes, a picture of the window. Text for a person, JSON and exit codes for a script or an AI
  agent, and `hitpad watch` for programs that show hitpad in their own way. A command starts
  hitpad in the tray when it is not running.
- **A skill for AI agents**: `hitpad skill install`, or **Connect** in the settings.
- **Themes.** Dark, light and color, as in the system by default. A small file gives the window
  other colors, sizes, fonts and icons and hides what you do not need; the window changes as you
  save it.
- **16 languages**, start at login.
- **"Open With"** in the Finder and the Explorer opens a sound in the editor.
- **A portable version for Windows** that keeps its data next to the program.

### Known Limitations

- The builds are not signed with a paid certificate. macOS opens the app only after
  **Privacy & Security → Open Anyway**, and Windows shows a SmartScreen warning.
- On Wayland global hotkeys do not work. Bind the commands to keys in the settings of the
  desktop.
- On GNOME the tray icon needs an extension.
- AAC with more than two channels and files longer than three hours are not imported.
- hitpad does not say when the installed macOS driver is older than the program.
