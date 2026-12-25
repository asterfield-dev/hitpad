<p align="center"><img src="assets/icon.png" width="96" height="96" alt=""></p>

<h1 align="center">hitpad</h1>

<p align="center"><strong>A soundboard for calls, games and streams.</strong><br/>Press a tile, and the people in your call hear the sound together with your voice.<br/>macOS, Windows and Linux.</p>

<p align="center">
  <a href="#install"><img src="https://img.shields.io/badge/status-not%20released-DCD6F2?style=for-the-badge&labelColor=0f172a" alt="status: not released"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/rust-1.92-DEA584?style=for-the-badge&logo=rust&logoColor=white&labelColor=0f172a" alt="rust version"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache%202.0-334155?style=for-the-badge&labelColor=0f172a" alt="license"></a>
</p>

<p align="center">
  <a href="#what-it-does">What It Does</a> ·
  <a href="#install">Install</a> ·
  <a href="#set-up-discord">Set Up Discord</a> ·
  <a href="#hotkeys-and-commands">Hotkeys And Commands</a> ·
  <a href="#limits">Limits</a> ·
  <a href="#build-it">Build It</a> ·
  <a href="#docs">Docs</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/readme-dark.png">
  <img src="docs/img/readme-light.png" alt="The window of hitpad: tiles with sounds, two of them playing, and the volumes below">
</picture>

---

## What It Does

hitpad mixes your microphone with the sounds and gives the result to other programs as a
microphone of its own. Discord, OBS and games see it in their list of devices.

- **Even volume.** Every sound is measured in LUFS when you add it and played equally
  loud. The file you added stays as it was.
- **Ducking.** While you talk, the sounds get 12 dB quieter for the others and come back
  when you stop. The threshold follows the noise in your room.
- **Two volumes.** One for your headphones, one for everyone else.
- **The microphone is open only while somebody listens.** hitpad takes it when a call begins and
  gives it back a minute after the end.
- **An editor for each sound.** Trim, fades, volume, a hotkey, and what a second press
  does: start over, overlap, stop, pause, or play only while the key is held.
- **A mini panel** in the menu bar or tray, with your favorite sounds and both volumes.
- **Your own look.** Colors, sizes, icons and the parts to hide are in a small file, and the
  window changes as you save it: [`docs/themes.md`](docs/themes.md).
- **Sound from audio and video files**: mp3, wav, ogg, opus, flac, m4a, aac, aiff, caf,
  mp4, mov, mkv and webm.

There is no account and no telemetry. hitpad goes online for one thing: once a day it asks GitHub
for the number of the newest version. A new one installs itself while nobody hears hitpad, and
**Settings → App → Updates** turns that off.

On an Apple Silicon Mac hitpad takes about 30 MB of memory in the tray and less than 0.1% of the
CPU while nothing plays.

---

## Install

There is no release yet. Until the first one, [build it from source](#build-it). After it, one
line installs hitpad, and from then on hitpad updates itself.

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/asterfield-dev/hitpad/main/scripts/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/asterfield-dev/hitpad/main/scripts/install.ps1 | iex
```

The script takes the newest release from GitHub, compares it with its checksums and puts hitpad
into your own user folder, on macOS into **Applications**. It asks for no administrator rights.

Or take a file from the [releases](https://github.com/asterfield-dev/hitpad/releases):

| System | File | Needs |
|:--|:--|:--|
| macOS | `hitpad-<version>.dmg` | macOS 11 or later, Apple Silicon or Intel |
| Windows | `hitpad-<version>-windows-x64-setup.exe`, or `-portable.zip` to run without installing | Windows 10 or later, 64-bit |
| Linux | `hitpad-<version>-linux-x86_64.tar.gz`, unpack and run `./install.sh` | glibc 2.35 or later, PipeWire or PulseAudio, `pactl` |

On macOS open the image and double-click hitpad: its window puts the program into
**Applications** and starts it from there. Dragging it to the folder works too. The installer for
Windows opens the same window. On Windows and Linux hitpad goes into your own user folder and needs
no administrator rights.

The files are not signed with a paid certificate, so the system warns once about those that a
browser downloaded. On macOS allow the app in **System Settings → Privacy & Security → Open
Anyway**. On Windows press **More info → Run anyway**. For the same reason a new version on macOS
waits until you press **Update now**, and macOS may ask for the microphone again after it.

---

## Set Up Discord

The first page of hitpad asks for your microphone and headphones and sets up the virtual
microphone, the device that other programs listen to.

| System | Virtual microphone | What you do |
|:--|:--|:--|
| macOS | a driver that comes with hitpad | press **Install** and enter your password; the sound of all programs stops for about two seconds |
| Windows | your own microphone, hitpad adds the sounds to it | press **Turn on** and agree to the question of Windows; the sound of all programs stops for a second or two |
| Linux | a device that hitpad adds to PipeWire or PulseAudio while it runs | nothing |

Then, in Discord:

1. Open **User Settings → Voice & Video**.
2. Choose **Hitpad Microphone** as the input device. On Windows leave your own microphone there.
3. Turn noise suppression off. It removes everything that is not speech, your sounds too.

In OBS, a game or another call, choose the same microphone. Keep hitpad running: your voice
goes through it, so without it the others hear silence. On Windows only the sounds come from
hitpad, and your voice is there without it too.

Voice messages in Telegram for macOS do not follow the microphone chosen in its settings, that one is
for calls. They record the input of the system: for them choose **Hitpad Microphone** in **System
Settings → Sound → Input**, and your own microphone again when you close hitpad.

If Windows does not take the effect, hitpad offers [VB-CABLE](https://vb-audio.com/Cable/), a free
program by VB-Audio. Then the input device in Discord is **CABLE Output**.

---

## Hotkeys And Commands

No hotkeys are set at first. A sound gets one in its editor; the ones for stopping
everything, the microphone, the ducking, the window and the mini panel are in
**Settings → Hotkeys**. They work while another program is in front. Letters and digits
need Ctrl, Alt or ⌘ (Win); F1 to F24 and the numpad work alone.

In the window, start typing to search and press Enter to play what was found. The arrows
move between tiles, F2 edits a sound, Delete removes it.

All that the window does can be typed too, by you, a script or an AI agent. hitpad starts in the
tray when it is not running:

```sh
hitpad play airhorn        # a name, a part of it, or an id from the list
hitpad play airhorn --me   # only in your headphones
hitpad stop                # all sounds, or one: hitpad stop airhorn
hitpad mic toggle          # or on, off
hitpad add horn.mp3        # without the window, hitpad open horn.mp3 for the editor
hitpad set horn start=0.35 fade_out=200ms hotkey=Ctrl+Shift+K
hitpad settings duck_depth 12
hitpad shot window.png     # a picture of the window
hitpad help                # the rest
```

**Settings → App → AI agents** teaches Claude Code, Codex and others to use it, as does
`hitpad skill install`. For programs of your own there is JSON and a stream of events, see
[`docs/commands.md`](docs/commands.md).

| System | Where `hitpad` is |
|:--|:--|
| macOS | `/Applications/hitpad.app/Contents/MacOS/hitpad`; as `hitpad` after the script, if `~/.local/bin` is in `PATH` |
| Windows | `%LOCALAPPDATA%\Programs\hitpad\hitpad.exe` |
| Linux | `~/.local/bin/hitpad` |

---

## Limits

- Wayland does not let a program listen for keys pressed in other windows. Bind the
  commands above to keys in the settings of your desktop.
- GNOME shows tray icons only with an extension, such as AppIndicator.
- On Windows a program that takes the microphone for itself alone (exclusive mode) gets your
  voice without the sounds. On Arm64 and on Windows 10 before 1803 hitpad needs VB-CABLE.
- AAC sound with more than two channels is not supported.
- A file can be up to three hours long.

---

## Build It

You need Rust 1.92 or later, and Python 3 for the packages.

| System | Also needed | Package |
|:--|:--|:--|
| macOS | Xcode Command Line Tools | `scripts/bundle-macos.sh` makes `dist/hitpad.app` |
| Windows | NSIS 3 and Git Bash | `scripts/bundle-windows.sh` makes the installer and the zip |
| Linux | `libasound2-dev libxkbcommon-x11-dev libfontconfig1-dev` | `scripts/bundle-linux.sh` makes the `tar.gz` |

To run it without a package: `cargo run --release`. On macOS the virtual microphone needs
the driver, which comes with the package or from `scripts/build-driver.sh`.

---

## Docs

| Document | Purpose |
|:--|:--|
| [Architecture](docs/architecture.md) | The crates, the way of the sound, the rules of the audio thread |
| [Virtual microphone](docs/driver.md) | What it is on each system, how it is installed, checked and removed |
| [Themes](docs/themes.md) | A look of your own, from a color to the icons |
| [Commands and agents](docs/commands.md) | Everything `hitpad` understands in a terminal, JSON, events |
| [Design](docs/design.md) | How the window looks and moves |
| [Translating](docs/translating.md) | How to correct a translation or add a language |
| [Versioning](docs/versioning.md) | What a version number means here |
| [Releases](docs/releases.md) | How a release is made |
| [Changelog](CHANGELOG.md) | What changed |
| [Security](SECURITY.md) | How to report a vulnerability |
| [AGENTS.md](AGENTS.md) | Rules for coding agents and contributors |

---

<p align="center">
  <a href="https://slint.dev"><picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-dark.svg"><img alt="#MadeWithSlint" src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg" height="48"></picture></a>
</p>

<p align="center">
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="LICENSE">Apache-2.0</a> ·
  <a href="NOTICE">NOTICE</a>
</p>

<p align="center">
  hitpad is open source software by Asterfield.<br/>
  Copyright 2026 Asterfield.
</p>
