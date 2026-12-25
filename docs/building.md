# Building hitpad

You need Rust 1.92 or later, and Python 3 for the packages.

| System | Also needed | Package |
|:--|:--|:--|
| macOS | Xcode Command Line Tools | `scripts/bundle-macos.sh` makes `dist/hitpad.app` |
| Windows | NSIS 3 and Git Bash | `scripts/bundle-windows.sh` makes the installer and the zip |
| Linux | `libasound2-dev libxkbcommon-x11-dev libfontconfig1-dev` | `scripts/bundle-linux.sh` makes the `tar.gz` |

To run it without a package: `cargo run --release`. On macOS the virtual microphone needs
the driver, which comes with the package or from `scripts/build-driver.sh`.

How the code is put together is in [architecture.md](architecture.md), the checks before a commit in
[AGENTS.md](../AGENTS.md).
