// SPDX-License-Identifier: Apache-2.0
//! The wave for the pictures: how tall the bars are, as src/wave.rs makes them from a real file.

/// Like a trombone: silence, four notes, silence.
pub fn sample(count: usize) -> Vec<f32> {
    (0..count)
        .map(|i| {
            let t = i as f32 / count as f32;
            if !(0.14..0.86).contains(&t) {
                return 0.0;
            }
            let note = (t - 0.14) / 0.72 * 4.0;
            let decay = (1.0 - note.fract()).powf(if note >= 3.0 { 0.6 } else { 1.4 });
            (0.25 + 0.75 * decay) * grain(i)
        })
        .collect()
}

/// A click of 0.3 s: loud at once and gone.
pub fn click(count: usize) -> Vec<f32> {
    (0..count).map(|i| (-5.0 * i as f32 / count as f32).exp() * grain(i)).collect()
}

/// Ten minutes of talk: phrases, pauses, never the same.
pub fn talk(count: usize) -> Vec<f32> {
    (0..count)
        .map(|i| {
            let x = i as f32;
            let phrase = ((x * 0.11).sin() + (x * 0.043).sin()).clamp(0.04, 1.0);
            phrase * (0.45 + 0.55 * grain(i * 3))
        })
        .collect()
}

fn grain(i: usize) -> f32 {
    0.55 + 0.45 * ((i * 7919 % 101) as f32 / 101.0)
}
