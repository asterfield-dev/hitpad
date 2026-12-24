//! Волна для редактора: столбики по пикам, маска покрытия вместо цвета.
//! Цвет накладывает интерфейс, поэтому смена темы картинку не трогает.

use kvak_library::Peaks;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// `width` и `height` в физических пикселях, `scale`: масштаб окна.
pub fn render(peaks: &Peaks, frames: u64, width: u32, height: u32, scale: f32) -> Image {
    let (width, height) = (width.max(1), height.max(1));
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    let stride = width as usize;
    let pixels = buffer.make_mut_slice();
    let bar = (2.0 * scale).round().max(1.0) as usize;
    let pitch = bar + scale.round().max(1.0) as usize;
    let half = height as f32 / 2.0;
    // Сверху и снизу поле под ручки фейдов.
    let reach = half - 12.0 * scale;

    let columns = peaks.columns(0..frames, frames, stride.div_ceil(pitch));
    // Волна во всю высоту: у тихой записи начало и конец должны быть видны так
    // же, как у громкой. Почти тишину не раздуваем.
    let loudest = columns.iter().fold(0.0f32, |max, (low, high)| max.max(high.abs()).max(low.abs()));
    let reach = reach / loudest.clamp(0.03, 1.0);
    for (i, (low, high)) in columns.into_iter().enumerate() {
        // Тишина тоже видна: волосяная линия посередине.
        let up = (high.max(0.0) * reach).max(scale / 2.0);
        let down = (-low.min(0.0) * reach).max(scale / 2.0);
        let (top, bottom) = ((half - up).round() as usize, (half + down).round() as usize);
        let left = i * pitch;
        for y in top..bottom.min(height as usize) {
            for pixel in &mut pixels[y * stride + left..(y * stride + left + bar).min((y + 1) * stride)] {
                *pixel = Rgba8Pixel { r: 255, g: 255, b: 255, a: 255 };
            }
        }
    }
    Image::from_rgba8(buffer)
}
