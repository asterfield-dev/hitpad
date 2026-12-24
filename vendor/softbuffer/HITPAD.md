# softbuffer 0.4.8 with a change for macOS

A copy of [softbuffer 0.4.8](https://github.com/rust-windowing/softbuffer) (commit
`d871852faa1137d4615b99b9ad31c3ba80f345b5`, MIT OR Apache-2.0, license files next to it). Slint
draws the window through it with the software renderer.

## Why

The old path (`src/backends/cg.rs`) allocates a new buffer for every frame and hands it over
through `CGImage`, and CoreAnimation copies the frame to itself. `age()` is always 0 there, so
Slint redraws the whole window even if only one tile changed.

A 980×660 window on Retina, one frame is 10 MB, median of 9 runs on M1 Pro, macOS 27.3:

|                                              | before | after |
| -------------------------------------------- | ------ | ----- |
| `phys_footprint` at rest                     | 58 MB  | 29 MB |
| right after 10 s of animation                | 58 MB  | 47 MB |
| a second after it                            | 58 MB  | 28 MB |
| after 120 size changes                       | 78 MB  | 28 MB |
| window hidden                                | 48 MB  | 19 MB |
| CPU, one tile changing 60 times per second   | 55 %   | 3.7 % |

The "window hidden" line, the last one about memory, comes from a single run. An empty AppKit
window on the same system takes 15 MB.

## What changed

- `src/backends/iosurface.rs`: a new backend for macOS, how it works is at the top of the file.
- `src/backends/mod.rs`, `src/backend_dispatch.rs`: macOS picks it. iOS and other Apple
  platforms keep `cg.rs`, which is untouched. So are the other platforms.
- `Cargo.toml`: the `objc2-io-surface` dependency and the `objc2-*` features it needs; the
  benchmark, the examples and the dev dependencies are removed; doctest is off because the
  examples need winit; `publish = false` and its own `[workspace]`.

All changes in files that are not ours are marked with the word `hitpad`.

## What to know

- A width that is not a multiple of 4 pixels. CoreAnimation shows an `IOSurface` only with a
  row stride that is a multiple of 16 bytes, and softbuffer 0.4 has to give out one solid
  slice. The rows are spread out in place before a present. This takes no extra memory but
  costs 1-2 ms per frame. On Retina this is half of the widths in points (the odd ones).
- During an animation there are two surfaces, sometimes three: the compositor may be late to
  let a frame go. If all three are taken, `buffer_mut` waits up to 20 ms. After half a second
  of rest one is left.
- A hidden window (`orderOut`, Cmd+H) marks its frame as purgeable: the system may take it,
  and then a redraw is asked for when the window is shown. There is no notice if the window
  was fully covered at the moment it was hidden; then its 10 MB stay with the process.
- A window minimized to the Dock holds 10 MB more: the compositor does not let go of the
  previous frame.
- When the window becomes visible again, the backend asks for a redraw. This works around a
  Slint 1.19 bug: `WinitSoftwareRenderer::occluded` clears the partial redraw cache along with
  the property subscriptions and asks for no frame, after which the window does not notice
  changes. When Slint fixes it, the workaround can go (`Observer::update_occlusion`).
- Not checked on Intel. The row stride there comes from `IOSurfaceAlignProperty`.

## Testing

```sh
cd vendor/softbuffer && CARGO_TARGET_DIR=/tmp/softbuffer cargo test
```

The tests create real `IOSurface`s but open no window. Frames show in `tracing` at the `trace`
level, target `softbuffer`: the age of the buffer, how many pixels were drawn, how many spare
surfaces there are.

## How to update

1. Check whether `IOSurface` made it into softbuffer itself:
   [#329](https://github.com/rust-windowing/softbuffer/pull/329),
   [#389](https://github.com/rust-windowing/softbuffer/pull/389). If it did and Slint moved to
   that version, the copy is no longer needed: delete the folder and the `[patch.crates-io]`
   line.
2. Otherwise take the sources of the new 0.4.x from `~/.cargo/registry/src` and carry over
   `iosurface.rs` and the places marked `hitpad`. Take `Cargo.toml` from `Cargo.toml.orig`.
3. Check against the new `cg.rs` what `iosurface.rs` borrows from it: creating the layer, the
   observer of `bounds` and `contentsScale`.
4. The version in `Cargo.toml` must fit what Slint requires, otherwise cargo takes softbuffer
   from crates.io. The sign: the warning `Patch ... was not used` during the build.
