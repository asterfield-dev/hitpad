# AGENTS.md

This file is for coding agents working on hitpad, a soundboard for macOS, Windows and Linux.
What it does is in [`README.md`](README.md), how it is built in
[`docs/architecture.md`](docs/architecture.md). Read the second before changing the engine.

## Project Shape

- One Cargo workspace.
  - `crates/dsp`: loudness, resampler, ducker, limiter, queues. No dependencies, no I/O.
  - `crates/engine`: devices, mixer, voices, reading from disk.
  - `crates/library`: the model of a sound and of the settings, import, storage.
  - `crates/platform`: virtual microphone, hotkeys, start at login, commands, folders, updates.
  - `crates/driver`: the virtual microphone for macOS, loaded by the audio server.
  - `crates/apo`: the effect in the microphone on Windows, loaded by the audio engine.
  - `crates/app`: the program. `src` is the controller, `ui` the window in Slint, `lang` the
    translations.
- `library`, `engine` and `platform` do not depend on each other. What joins them goes into
  `app`.
- `vendor/softbuffer` and `vendor/opus-decoder` are changed copies of other projects. Keep
  changes there small, mark them with `hitpad` and describe them in the `HITPAD.md` of each.
- `assets/icon.*`, `assets/macos/hitpad.icon`, `assets/macos/dmg`, `assets/starter`,
  `docs/img/*.svg` and `crates/app/ui/fonts` are made by scripts in `scripts/`. Change the
  script, not the file.
- `scripts/install.sh` and `scripts/install.ps1` are run by people straight from `main`: what
  is pushed there is live.
- `docs/driver.md` is about the virtual microphone on each system, `docs/design.md` about
  the look and the motion of the window, `docs/themes.md` about the file of a theme,
  `docs/commands.md` about the commands.

## The Audio Thread

A mistake here is a click in somebody's call.

- In a callback of a device do not allocate, free, lock, wait, log, read a file or panic.
  That covers all that `Mixer`, `Pump`, `Ducker`, `Limiter` and the bridges do for a block.
- What has finished playing goes to `hitpad-io` as `Trash` and is dropped there.
- A parameter that changes the sound is smoothed. A jump of a gain is heard as a click.
- Inside there is one format: 48 kHz, `f32`, interleaved stereo. Never change the rate or
  the format of a device of the person.
- Do not open the microphone without a reason listed in `plan` (`crates/engine/src/control.rs`).
  A Bluetooth headset then goes into its call mode.
- An idle hitpad draws no frames and runs no timers that are not needed. Memory in the tray
  and the load when idle are features: measure before and after a change that can touch them.

## The Driver

- `crates/driver` runs inside a process of macOS. It allocates nothing, cannot panic and has
  no dependencies. `scripts/build-driver.sh` refuses a file where that is not so.
- Check it with `scripts/build-driver.sh --check`. The harness loads the driver as the
  system does and installs nothing.
- `crates/driver/install.sh` and `uninstall.sh` run as root with their text built into the
  program. Whatever they read from the disk of the person is not trusted: they copy first
  and compare the copy with the sums. Keep it so.

## Never

- **Never install, replace or remove the driver, and never restart `coreaudiod`, unless the
  person at that computer agreed to it in this conversation.** It stops the sound of all
  programs, a running call too. The same goes for the **Install** button, for `sudo` in any
  form, and for `scripts/check-windows.sh` on somebody's own Windows.
- Never ask for a password or type one.
- Never start hitpad on the library of the person. Give it an empty folder:
  `HITPAD_HOME=$(mktemp -d)`. It still plays sounds and opens the microphone, so ask first.
- Never print or commit a secret: a signing identity, a certificate, a token, `.env`, the
  content of `instance.port`. No personal data in the repository either: no names, mail
  addresses, home folders or addresses of servers, also not in tests and screenshots.
- Never add network access to the program beside `crates/platform/src/update`: once a day it asks
  GitHub for the newest version and brings it. No telemetry, nothing about the person or the
  computer in a request, no other address. That is a decision of the owner.
- Never let an update in without the signature, or while somebody may hear hitpad. The private key is a
  secret like the others.
- Never add a recording made by somebody else unless it is CC0 on the page of its author and the
  owner chose it. Read that page, not a list of somebody else. A CC0 label on a piece of a film,
  a game or a song is worth nothing. Name the recording in `NOTICE`, and its address and checksum
  in `scripts/sounds.py`, which makes the starter sounds.
- Do not put the installer of VB-CABLE into a release without a decision of the owner. Its
  author allows it as it is and with his site named, but it is closed code of somebody else.
- Never take the Slint badge out of `README.md`. The license of Slint asks for it.

## Window And Words

- Colours are only in `crates/app/ui/theme.slint`. Screens are put together from the parts
  in `ui/kit`. Read `docs/design.md` before adding a new one.
- Every text a person reads is in `@tr`, in English, with a line `// i18n:` above it where
  the string alone does not say what it means.
- After adding, changing or removing a string run `scripts/i18n.py update`, fill in the new
  strings in every language and run `scripts/i18n.py`. See
  [`docs/translating.md`](docs/translating.md).
- Errors of `library`, `engine` and `platform` are an `enum`. The window has the words for
  them, their `Display` goes to the terminal in English.

## Code Style

- `cargo fmt`, and no warnings from `clippy`.
- A new crate has to earn its place: first the standard library, then a hundred lines of our
  own, then a crate with the features that are not needed turned off.
- `unsafe` has a `// SAFETY:` line that says why it is sound.
- A comment says what the code cannot: why, or what breaks without it.
- Everything new is written in English, as in the whole family: docs, comments, commit
  messages. Plain words, short sentences, no em dashes.
- Avoid broad refactors while changing behavior.

## Versioning

- Work on `dev`. Pre-releases (`-alpha.N`, `-beta.N`, `-rc.N`) are tagged on `dev`; stable
  versions are tagged on `main`, on the merge commit from `dev`.
- Follow `docs/versioning.md`. The line starts at `v0.1.0`.
- Treat the surface listed there under "Breaking-sensitive surface" as breaking before
  `v1.0.0` too.
- The first part of `docs/versioning.md` and of `docs/releases.md` is the same text in every
  repository of the family. Do not edit it here alone.

## Changelog And Releases

- Keep notable changes under `## Unreleased` in `CHANGELOG.md`, in the same work that makes
  them. Exactly one `## Unreleased`, always at the top.
- Follow `docs/releases.md` for the sections and the release workflow.
- Do not push, tag or publish without explicit permission, even when the work is done and
  everything builds.

## Planning

- Tasks and their status live in GitHub issues, not in files. The family's
  [Asterfield board](https://github.com/orgs/asterfield-dev/projects/4) gathers them.
- A new issue says what to do in its title, and its body ends with "Done when …": the check
  that closes it.

## Working In This Checkout

- Other agents may work in the same checkout. Stage files by name; never `git add -A` or
  `git add .`.
- Commit messages and pull request descriptions do not name the agent or the model that helped:
  no `Co-Authored-By`, no session links.

## Verification

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
scripts/i18n.py
scripts/build-driver.sh --check                      # after a change in crates/driver, on macOS
scripts/build-apo.sh --check                         # after a change in crates/apo, on Windows or with Wine
cargo run -p hitpad --example checks                  # mouse and keys in the window, without a window
cargo run -p hitpad --example shots -- "$(mktemp -d)" # pictures of all screens, to look at
```

- The tests of the import need `ffmpeg` and are skipped without it.
- CI runs the first six on macOS, Windows and Linux, where they apply, and builds and
  checks the Windows installer.
- A test does not prove that the other side of a call hears the sound. Say so when nobody
  has tried it.

## License

Apache-2.0. Preserve `LICENSE` and `NOTICE`, and add to `NOTICE` whatever is bundled from
others. A library built into the program is listed by `scripts/licenses.py` by itself.
