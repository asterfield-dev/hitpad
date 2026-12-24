// SPDX-License-Identifier: Apache-2.0
//! The Windows icon in the tray, drawn for the size of the taskbar. Slint gives a ready picture
//! as it is, the taskbar shrinks it, and the edges of the tiles smear.
//!
//! The shape is that of scripts/icon.py. macOS and Linux take the picture it writes.

use slint::{Rgba8Pixel, SharedPixelBuffer};

/// The tile, the gap and the top left corner of the shape, px.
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
        // The spare pixel goes on top: the tail is light, and a centred shape looks raised.
        Self { tile, gap, left: (size - width) / 2, top: (size - height).div_ceil(2) }
    }
}

/// Three tiles, under them a two tile bubble with a tail down and left, and one more tile.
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
        // The edge of the tail runs at 45° and halves the last pixel of the row.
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
        // A custom scale in Windows gives sizes between the usual ones too.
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
                    // x + y from the corner of the tail: exactly its slanted edge.
                    _ => assert_eq!((x + y) - (left + tail), tile - 1, "{size} px: {x}, {y}"),
                }
            }
            // Four tiles, a two tile bubble with its gap, and the tail without the slanted edge.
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
