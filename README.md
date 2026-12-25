<p align="center"><img src="docs/img/hero.svg" width="100%" alt="hitpad"></p>

<h2 align="center">Press a tile, and the whole call hears it.</h2>

<p align="center">A free soundboard that plays through your microphone: in Discord, in games, on streams.<br/>No account, no telemetry, about 30 MB of memory in the tray.</p>

<p align="center"><a href="https://github.com/asterfield-dev/hitpad/releases/latest"><img src="docs/img/macos.svg" width="33.3%" alt="macOS 11 or later"></a><a href="https://github.com/asterfield-dev/hitpad/releases/latest"><img src="docs/img/windows.svg" width="33.3%" alt="Windows 10 or later"></a><a href="https://github.com/asterfield-dev/hitpad/releases/latest"><img src="docs/img/linux.svg" width="33.3%" alt="Linux with PipeWire or PulseAudio"></a></p>

## Install

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/asterfield-dev/hitpad/main/scripts/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/asterfield-dev/hitpad/main/scripts/install.ps1 | iex
```

Then open hitpad. Its first page finds your microphone and sets up the rest, and six sounds are ready
to play. A Mac asks for your password once, for the virtual microphone.

Rather take a file? They are in the [releases](https://github.com/asterfield-dev/hitpad/releases/latest), and
[here](docs/install.md) is what your system will say about them.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/readme-dark.png">
  <img src="docs/img/readme-light.png" width="100%" alt="The window of hitpad: tiles with sounds, two of them playing, and the volumes below">
</picture>

## Nobody rips their headphones off

<table>
  <tr>
    <td width="33%" valign="top"><img src="docs/img/loudness.svg" width="100%" alt="Five sounds of different loudness become equally loud"><br/><br/><b>Every sound equally loud.</b><br/>hitpad measures it when you add it. The file stays as it was.</td>
    <td width="33%" valign="top"><img src="docs/img/ducking.svg" width="100%" alt="A sound gets quieter while a voice speaks"><br/><br/><b>You talk, the sounds step back.</b><br/>12 dB quieter while you speak, and up again when you stop.</td>
    <td width="33%" valign="top"><img src="docs/img/volumes.svg" width="100%" alt="Your own volume goes down, the one for the others stays"><br/><br/><b>Your ears, their ears.</b><br/>One volume for your headphones, one for everybody else.</td>
  </tr>
</table>

- Drop in mp3, wav, flac, mp4, mkv and more, then cut and fade it in the editor.
- Give a sound a key and play it from inside the game.
- Your microphone is open only while somebody listens.
- One small file [repaints the whole window](docs/themes.md), icons included.
- 16 languages, and it starts in the one of your system.

## In Discord

1. **User Settings → Voice & Video → Input Device**: choose **Hitpad Microphone**. On Windows keep your
   own microphone, the sounds are already in it.
2. Turn **Noise Suppression** off. To it an air horn is noise.
3. Press a tile.

OBS, games and other calls: the same microphone. Voice messages in Telegram on a Mac need
[one more step](docs/install.md#the-virtual-microphone).

## Without the window

```sh
hitpad play airhorn        # --me plays it only to you
hitpad add horn.mp3
hitpad set horn start=0.35 hotkey=Ctrl+Shift+K
hitpad settings duck_depth 18
```

[Every command](docs/commands.md) answers in JSON too. **Settings → App → AI agents** teaches them to
Claude Code, Codex and others, and then you can just ask: "cut the silence off that horn and put it on F9".

---

<p align="center">
  <a href="docs/install.md">Install</a> ·
  <a href="docs/commands.md">Commands</a> ·
  <a href="docs/themes.md">Themes</a> ·
  <a href="docs/driver.md">Virtual microphone</a> ·
  <a href="docs/architecture.md">Architecture</a> ·
  <a href="docs/building.md">Build</a> ·
  <a href="docs/translating.md">Translate</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="SECURITY.md">Security</a>
</p>

<p align="center">
  <a href="https://github.com/asterfield-dev/hitpad/releases/latest"><img src="https://img.shields.io/github/v/release/asterfield-dev/hitpad?style=for-the-badge&label=release&labelColor=312B7F&color=443CB0" alt="release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache%202.0-443CB0?style=for-the-badge&labelColor=312B7F" alt="license: Apache 2.0"></a>
  <a href="docs/building.md"><img src="https://img.shields.io/badge/rust-1.92-443CB0?style=for-the-badge&labelColor=312B7F&logo=rust&logoColor=white" alt="rust 1.92"></a>
  <a href="docs/translating.md"><img src="https://img.shields.io/badge/languages-16-443CB0?style=for-the-badge&labelColor=312B7F" alt="16 languages"></a>
</p>

<p align="center">
  <a href="https://slint.dev"><picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-dark.svg"><img alt="#MadeWithSlint" src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg" height="48"></picture></a>
</p>

<p align="center">Open source by Asterfield. <a href="NOTICE">NOTICE</a></p>
