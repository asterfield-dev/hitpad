// SPDX-License-Identifier: Apache-2.0
mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::Dir;
use hitpad_library::{Prepared, prepare};

fn timed(src: &Path, dir: &Dir, best: &mut Duration) -> Prepared {
    let start = Instant::now();
    let p = prepare(src, &dir.path("tmp"), &mut |_| true).unwrap();
    *best = start.elapsed().min(*best);
    p
}

/// `opus-decoder` from crates.io takes a DFT the slow way, and an import of this file was 180
/// times slower than of the same sound without a codec. With our copy it is 4 times slower.
///
/// Both are measured here on the same machine, one right after the other, so it does not matter
/// how fast it is. A busy one can stop a run in the middle: the best run counts, and there are
/// more of them as long as the result looks bad.
#[test]
fn opus_costs_little_more_than_wav() {
    let dir = Dir::new();
    let opus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/starter/airhorn.opus");
    // What comes out of the import is the same sound as WAV.
    let wav = prepare(&opus, &dir.path("tmp"), &mut |_| true).unwrap();
    let (mut opus_best, mut wav_best) = (Duration::MAX, Duration::MAX);
    let mut runs = 0;
    while runs < 5 || (runs < 30 && opus_best > wav_best * 30) {
        timed(&opus, &dir, &mut opus_best).discard();
        let again = timed(&wav.wav, &dir, &mut wav_best);
        assert_eq!(again.frames, wav.frames);
        again.discard();
        runs += 1;
    }
    eprintln!("opus {opus_best:?}, wav {wav_best:?}, {runs} runs");
    assert!(opus_best <= wav_best * 30, "opus {opus_best:?}, wav {wav_best:?}, {runs} runs");
}
