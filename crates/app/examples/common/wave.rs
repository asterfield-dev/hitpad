//! Волна для редактора: столбики по пикам, маска покрытия вместо цвета.
//! Цвет накладывает интерфейс (`colorize`), поэтому смена темы картинку не трогает.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// `width` и `height` в физических пикселях, `scale`: масштаб окна.
pub fn render(peaks: &[[i8; 2]], width: u32, height: u32, scale: f32) -> Image {
    let (width, height) = (width.max(1), height.max(1));
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let stride = width as usize;
    let pixels = buffer.make_mut_slice();
    let bar = (2.0 * scale).round().max(1.0) as usize;
    let pitch = bar + scale.round().max(1.0) as usize;
    let half = height as f32 / 2.0;
    // Сверху и снизу поле под ручки фейдов.
    let reach = half - 12.0 * scale;

    for x0 in (0..stride).step_by(pitch) {
        let from = x0 * peaks.len() / stride;
        let to = ((x0 + pitch) * peaks.len()).div_ceil(stride).clamp(from + 1, peaks.len());
        let (low, high) =
            peaks[from..to].iter().fold((0i8, 0i8), |(low, high), p| (low.min(p[0]), high.max(p[1])));
        // Тишина тоже видна: волосяная линия посередине.
        let up = (high as f32 / 127.0 * reach).max(scale / 2.0);
        let down = (-(low as f32) / 128.0 * reach).max(scale / 2.0);
        let (top, bottom) = ((half - up).round() as usize, (half + down).round() as usize);
        for y in top..bottom.min(height as usize) {
            for pixel in &mut pixels[y * stride + x0..(y * stride + x0 + bar).min((y + 1) * stride)] {
                *pixel = Rgba8Pixel { r: 255, g: 255, b: 255, a: 255 };
            }
        }
    }
    Image::from_rgba8(buffer)
}

/// Похоже на тромбон: тишина, четыре ноты, тишина.
pub fn sample() -> Vec<[i8; 2]> {
    (0..1024)
        .map(|i| {
            let t = i as f32 / 1024.0;
            let note = ((t - 0.14) / 0.72 * 4.0).max(0.0);
            let body = if (0.14..0.86).contains(&t) {
                let decay = (1.0 - note.fract()).powf(if note >= 3.0 { 0.6 } else { 1.4 });
                0.25 + 0.7 * decay
            } else {
                0.0
            };
            let grain = 0.72 + 0.28 * ((i * 7919 % 101) as f32 / 101.0);
            let level = body * grain;
            [(-level * 120.0) as i8, (level * 126.0) as i8]
        })
        .collect()
}
