<img src="assets/icon.png" width="96" align="right" alt="">

# kvak

A free soundboard for macOS, Windows and Linux. You press a tile, and the people in your
call hear the sound together with your voice.

[Русская версия](README.ru.md)

![Main window](docs/img/main.png)

- **Even volume.** Every sound is measured in LUFS when you add it and played at the same
  loudness. The original file is never changed.
- **Ducking.** While you talk, the sound gets 12 dB quieter for the others and comes back
  when you stop. The threshold follows the noise in your room.
- **Two volumes.** One slider for your headphones, one for everybody else.
- **Editor on import.** Trim, fades, volume, hotkey and what a second press does: restart,
  overlap, stop, pause or play while held. Silence at the edges is cut for you.
- **Mini panel** in the tray or menu bar with your favorite sounds and both sliders.
- **Global hotkeys** and a command line: `kvak play airhorn`.
- Opens mp3, wav, ogg, opus, flac, m4a, aiff and the sound of mp4, mov, mkv and webm.

There is no account, no telemetry and no network access.

## How much it takes

Measured on an Apple M-series Mac, release build:

| | |
|---|---|
| Memory in the tray | 15 MB |
| Memory with the window open | 31 MB |
| CPU when idle | about 0.2 % |

## Install

Nothing is released yet, so build it from source. You need Rust 1.92 or newer.

```sh
scripts/bundle-macos.sh     # dist/kvak.app
scripts/bundle-linux.sh     # dist/kvak-*.tar.gz with install.sh
scripts/bundle-windows.sh   # installer and portable zip from a built kvak.exe
```

On Linux you need the headers first: `libasound2-dev libxkbcommon-x11-dev libfontconfig1-dev`.

### The virtual microphone

Other programs hear kvak through a virtual microphone. The first screen sets it up.

| System | What it is | What you do |
|---|---|---|
| macOS 11+ | our own driver, comes with the app | press Install, enter your password |
| Linux | a PipeWire or PulseAudio device made at start | nothing |
| Windows 10+ | [VB-CABLE](https://vb-audio.com/Cable/), a separate free program | download and install it once |

Then pick **Kvak Microphone** (**CABLE Output** on Windows) in Discord, OBS or the game. Turn
off noise suppression there: it removes everything that is not speech.

## Command line

```sh
kvak add horn.mp3        # open the editor with this file
kvak play airhorn        # by name, part of the name or id
kvak stop                # stop everything
kvak mic toggle
kvak mini                # show or hide the mini panel
kvak list
```

On Wayland programs cannot listen to global keys. Bind these commands in your desktop settings.

## Known limits

- The tray icon needs an extension on GNOME.
- On Windows the virtual microphone is a third-party driver, because Windows only loads
  signed ones.
- 5.1 AAC files are not supported.

## How it is built

| Crate | What it does |
|---|---|
| `kvak-dsp` | loudness, limiter, ducker, resampler; no I/O, no allocation while playing |
| `kvak-engine` | mixer and devices |
| `kvak-library` | import, peaks, storage |
| `kvak-platform` | hotkeys, autostart, virtual microphone, command socket |
| `kvak-driver` | the macOS audio driver |
| `kvak` | the window, written in [Slint](https://slint.dev) |

Interface pieces live in `crates/app/ui/kit`, colors and sizes in `crates/app/ui/theme.slint`.
More in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/DESIGN.md](docs/DESIGN.md) (in Russian).

## License

MIT, see [LICENSE](LICENSE). The starter sounds are synthesized by `scripts/sounds.py` and
come under the same license. Licenses of the libraries are shipped with the app.

<a href="https://slint.dev"><picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-dark.svg"><img alt="#MadeWithSlint" src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg" height="48"></picture></a>
