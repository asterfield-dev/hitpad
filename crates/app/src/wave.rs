// SPDX-License-Identifier: Apache-2.0
//! The wave of the editor: how tall every bar is, and nothing about pixels or colours.

use hitpad_library::Peaks;

/// Quieter than this the bars are not stretched any more: silence has to look like silence.
const QUIETEST: f32 = 0.03;

/// `count` bars over the whole sound, 0 to 1. The loudest one is 1: in a quiet recording the
/// start and the end must be as easy to see as in a loud one.
pub fn bars(peaks: &Peaks, frames: u64, count: usize) -> Vec<f32> {
    let columns = peaks.columns(0..frames, frames, count);
    let mut bars: Vec<f32> = columns.into_iter().map(|(low, high)| high.abs().max(low.abs())).collect();
    let loudest = bars.iter().copied().fold(QUIETEST, f32::max);
    bars.iter_mut().for_each(|bar| *bar /= loudest);
    bars
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_to_draw() {
        assert_eq!(bars(&Peaks::default(), 0, 3), [0.0; 3]);
        assert!(bars(&Peaks::default(), 100, 0).is_empty());
    }
}
