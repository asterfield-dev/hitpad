// SPDX-License-Identifier: Apache-2.0
//! Measures raw s16le 48 kHz stereo: `measure file.raw`. To compare with ffmpeg.
fn main() {
    let raw = std::fs::read(std::env::args().nth(1).expect("a file is needed")).unwrap();
    let data: Vec<f32> =
        raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
    let mut m = hitpad_dsp::loudness::Meter::new(2, 600);
    let t = std::time::Instant::now();
    m.push(&data);
    let l = m.finish();
    let secs = data.len() as f64 / 2.0 / 48_000.0;
    println!(
        "{:.2} LUFS, peak {:.2} dBTP, {:.0} times faster than real time",
        l.lufs,
        l.peak_db,
        secs / t.elapsed().as_secs_f64()
    );
}
