# opus-decoder 0.1.1 with a faster transform

A copy of [opus-decoder 0.1.1](https://github.com/TadeuszWolfGang/Rusopus) (commit
`82fe31d5d8e5aa6b94f1fc2e306d39c69f27e6e8`, folder `crates/opus-decoder`, MIT OR Apache-2.0).
The import decodes Opus with it: voice messages, webm, `.opus`. The package on crates.io has no
license files, these are from the repository. The crate follows the code of libopus, so the
license of libopus is here too, in `COPYING.libopus`.

## Why

The inverse MDCT of CELT needs a complex FFT of 60 to 480 points. The crate took a plain DFT
for it, `O(n^2)`, with a sine and a cosine in the innermost loop. A minute of music took ten
seconds to import, where an mp3 takes less than a tenth of a second.

User time of the CPU on an M1 Pro, release build, best of five runs (one run before the change).
The Mac was busy with other work.

| decoding only                             | before     | after  |
| ----------------------------------------- | ---------- | ------ |
| stereo, 128 kbit/s, 60 s                  | 10 228 ms  | 165 ms |
| CELT, stereo, 96 kbit/s, 20 ms, 12 s      | 2026 ms    | 28 ms  |
| the same with clicks (short blocks), 12 s | 558 ms     | 27 ms  |
| CELT, stereo, 96 kbit/s, 2.5 ms, 12 s     | 343 ms     | 36 ms  |
| CELT, stereo, 510 kbit/s, 20 ms, 12 s     | 2017 ms    | 77 ms  |
| hybrid, mono, 20 ms, 12 s                 | 454 ms     | 14 ms  |
| SILK, mono, 12 s                          | 5.3 ms     | 5.2 ms |
| `assets/starter/airhorn.opus`, 1.9 s      | 307 ms     | 3.5 ms |

| a whole import, 60 s of stereo | before  | after  |
| ------------------------------ | ------- | ------ |
| opus, 128 kbit/s               | 9877 ms | 200 ms |
| mp3                            | 64 ms   | 61 ms  |
| flac                           | 55 ms   | 58 ms  |

## What changed

- `src/celt/kiss_fft.rs`: a mixed-radix FFT (4, 5, 3, 2) with its factors computed once, for a
  decoder. It calculates in `f32`: the error against the definition in `f64` is -139 dB, far
  below the 16 bits the decoder gives out. The old DFT had `f64` inside but took pi from `f32`,
  and that error was larger.
- `src/celt/mdct.rs`: the buffers of the FFT are on the stack.
- `src/celt/cwrs.rs`: the counts of pulse vectors are a table made by the compiler, as in
  libopus. The original worked them out for every band.
- `src/celt/vq.rs`: the pulses are on the stack. The mask of short blocks is a `u32`, as in
  libopus. There can be 16 blocks, and the shift overflowed the `u8`: in a debug build that is
  a panic on good files.
- `src/lib.rs`: a hybrid packet that asks for more redundancy than it holds no longer panics.
  The redundancy is dropped, as in libopus.
- `src/packet.rs`: a packet can be as large as the format allows. The original refused more than
  1500 bytes, and the import lost the sound of 60 ms at 256 kbit/s or of 120 ms at 128 kbit/s.
- The leftovers of debugging are gone, about 3700 lines in `src/celt`, `src/silk` and `lib.rs`:
  blocks that write JSON to a file, counters, and the parameters that carried the number of
  the packet to them.
- `Cargo.toml`: the benchmark and the dev dependencies are removed; `publish = false` and its
  own `[workspace]`. The tests that read the vectors of the RFC are not in the copy.

Apart from what was deleted, the changes in the code are marked with the word `hitpad`.

## Did the debugging code run

Yes, in two places in `CeltDecoder::decode_frame_with_ec`. Each frame with CELT opened a log
for appending under an absolute path in the home folder of the author, and once more if it had
a postfilter. Everywhere else that folder does not exist, so it was one or two failed system
calls for a frame. On a computer with such a folder it would have written there. The other
blocks, those with `.cursor` in the current folder too, were behind conditions that are always
false.

## Compared with the original

- 109 files encoded by libopus from synthesized signals (all modes, frames of 2.5 to 120 ms,
  mono and stereo, 8 to 510 kbit/s) and the 12 vectors of RFC 8251: the largest difference
  is 4 steps of 16 bits, and 1.7 % of 142 million samples differ at all. Files with nothing but
  SILK are the same bit for bit. So is the state of the range decoder after every packet.
- Packets of all files in random order, with losses, at every output rate: 7 steps.
- Against libopus no file got worse. Where the crate follows libopus closely the error went down:
  from -84 dB to -103 dB for the first line of the table.
- The conformance tests of the crate pass on the 12 vectors before and after.
- 4.3 million packets, a part of them broken at random, in a build with checks for overflow:
  no panic. In a release build of the original it was about one in 100 000.

## What to know

These are in the original too and were left alone:

- `decode_float` goes through 16 bits.
- Hybrid mono and music at low bitrates are not exactly what libopus gives: the error is -32 to
  -60 dB. `opus_compare` still accepts it.
- A decoder with one channel gives the left channel of a stereo packet of SILK, not the average
  ([#10](https://github.com/TadeuszWolfGang/Rusopus/issues/10)).

## Testing

```sh
cd vendor/opus-decoder && CARGO_TARGET_DIR=/tmp/opus-decoder cargo test
```

For the vectors of the RFC take `tests` of the original and put it next to `src`. Unpack
[the vectors](https://opus-codec.org/static/testvectors/opus_testvectors-rfc8251.tar.gz), add a
`vectors.txt` with a line `testvector01 testvector01.bit testvector01.dec 48000 2` for each of
the 12, and run with `OPUS_TESTVECTORS_DIR` and `cargo test --release -- --include-ignored`.

`crates/library/tests/speed.rs` fails if an import of Opus is slow again.

## How to update

1. The repository has an FFT of its own since July 2026 (commit `ecb22cf694`), but no release
   with it: [#4](https://github.com/TadeuszWolfGang/Rusopus/issues/4). It takes 252 ms for the
   first line of the table. The debugging code
   ([#8](https://github.com/TadeuszWolfGang/Rusopus/issues/8)) and both panics
   ([#5](https://github.com/TadeuszWolfGang/Rusopus/pull/5),
   [#6](https://github.com/TadeuszWolfGang/Rusopus/pull/6)) were still there in December 2026.
2. If a release fixes these, the copy is no longer needed: delete the folder and its line in
   `[patch.crates-io]`, and run `cargo test -p hitpad-library`.
3. The version in `Cargo.toml` must fit what `crates/library` asks for, otherwise cargo takes
   the crate from crates.io. The sign: the warning `Patch ... was not used` during the build.
