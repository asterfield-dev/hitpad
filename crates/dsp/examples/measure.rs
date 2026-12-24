//! Измеряет сырой s16le 48 кГц стерео: `measure файл.raw`. Для сверки с ffmpeg.
fn main() {
    let raw = std::fs::read(std::env::args().nth(1).expect("нужен файл")).unwrap();
    let data: Vec<f32> =
        raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
    let mut m = kvak_dsp::loudness::Meter::new(2, 600);
    let t = std::time::Instant::now();
    m.push(&data);
    let l = m.finish();
    let secs = data.len() as f64 / 2.0 / 48_000.0;
    println!(
        "{:.2} LUFS, пик {:.2} dBTP, быстрее реального времени в {:.0} раз",
        l.lufs,
        l.peak_db,
        secs / t.elapsed().as_secs_f64()
    );
}
