//! Значок трея для Windows, нарисованный под размер панели задач. Готовую картинку Slint
//! отдаёт как есть, панель её ужимает, и края плиток мажутся.
//!
//! Фигура та же, что в scripts/icon.py. macOS и Linux берут картинку, которую пишет он.

use slint::{Rgba8Pixel, SharedPixelBuffer};

/// Плитка, зазор и левый верхний угол фигуры, px.
#[derive(Debug, PartialEq)]
struct Grid {
    tile: u32,
    gap: u32,
    left: u32,
    top: u32,
}

impl Grid {
    fn of(size: u32) -> Self {
        let (tile, gap) = (size / 4, (size + 7) / 16);
        let (width, height) = (3 * tile + 2 * gap, 3 * tile + gap);
        // Лишний пиксель сверху: хвост лёгкий, и по центру фигура выглядит поднятой.
        Self { tile, gap, left: (size - width) / 2, top: (size - height).div_ceil(2) }
    }
}

/// Три плитки, под ними пузырь на две плитки с хвостом вниз влево и ещё одна плитка.
pub fn draw(size: u32, [r, g, b]: [u8; 3]) -> SharedPixelBuffer<Rgba8Pixel> {
    let Grid { tile, gap, left, top } = Grid::of(size);
    let mut buffer = SharedPixelBuffer::new(size, size);
    let pixels = buffer.make_mut_slice();
    let mut row = |x: u32, y: u32, width: u32, a: u8| {
        let start = ((top + y) * size + left + x) as usize;
        pixels[start..start + width as usize].fill(Rgba8Pixel { r, g, b, a });
    };
    let step = tile + gap;
    for y in 0..tile {
        for x in [0, step, 2 * step] {
            row(x, y, tile, 255);
        }
        row(0, step + y, step + tile, 255);
        row(2 * step, step + y, tile, 255);
        // Край хвоста идёт под 45° и делит крайний пиксель строки пополам.
        let whole = tile - 1 - y;
        row(0, step + tile + y, whole, 255);
        row(whole, step + tile + y, 1, 128);
    }
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_of_every_scale() {
        let expected =
            [(16, 4, 1, 1), (20, 5, 1, 1), (24, 6, 1, 2), (28, 7, 2, 1), (32, 8, 2, 2), (44, 11, 3, 2)];
        for (size, tile, gap, left) in expected {
            let grid = Grid::of(size);
            assert_eq!((grid.tile, grid.gap, grid.left), (tile, gap, left), "{size} px");
        }
    }

    #[test]
    fn only_the_tail_has_half_tones() {
        // Свой масштаб в Windows даёт и размеры между обычными.
        for size in 16..=64 {
            let Grid { tile, gap, left, top } = Grid::of(size);
            let tail = top + 2 * tile + gap;
            let picture = draw(size, [255; 3]);
            let mut solid = 0;
            for (at, pixel) in (0u32..).zip(picture.as_slice()) {
                let (x, y) = (at % size, at / size);
                match pixel.a {
                    0 => {}
                    255 => solid += 1,
                    // x + y от угла хвоста: ровно его косой край.
                    _ => assert_eq!((x + y) - (left + tail), tile - 1, "{size} px: {x}, {y}"),
                }
            }
            // Четыре плитки, пузырь на две плитки с зазором и хвост без косого края.
            assert_eq!(solid, 6 * tile * tile + gap * tile + tile * (tile - 1) / 2, "{size} px");
        }
    }

    #[test]
    fn small_sizes_do_not_panic() {
        for size in 0..16 {
            draw(size, [0; 3]);
        }
    }
}
