//! Everything drawn by hand, in skin pixels.
use crate::player::SCALE;
use gpui::{canvas, fill, point, prelude::*, px, rgb, size, Bounds, Canvas, Pixels, Point, Window};
use std::sync::Arc;

pub const PANEL: u32 = 0x33364a;
pub const LIGHT: u32 = 0x6f7490;
pub const DARK: u32 = 0x14151f;
pub const LCD: u32 = 0x05070a;
pub const GREEN: u32 = 0x25e667;
pub const DIM: u32 = 0x123c20;
pub const FAINT: u32 = 0x2c7a45;
pub const SELECTED: u32 = 0x24357a;
pub const BRIGHT: u32 = 0xd5d8e8;
pub const GOLD: u32 = 0xe5b94f;
/// What is on Spotify and not in the library, and its unlit light.
pub const AMBER: u32 = 0xffb347;
pub const AMBER_DIM: u32 = 0x4a3413;
pub const WHITE: u32 = 0xffffff;

pub const PREVIOUS: &[&str] = &[
    "#...#", "#..##", "#.###", "#####", "#.###", "#..##", "#...#",
];
pub const PLAY: &[&str] = &[
    "#....", "##...", "###..", "####.", "###..", "##...", "#....",
];
pub const PAUSE: &[&str] = &[
    "##.##", "##.##", "##.##", "##.##", "##.##", "##.##", "##.##",
];
pub const STOP: &[&str] = &[
    "......", "######", "######", "######", "######", "######", "######",
];
pub const NEXT: &[&str] = &[
    "#...#", "##..#", "###.#", "#####", "###.#", "##..#", "#...#",
];
pub const ADD: &[&str] = &[
    "...#...", "..###..", ".#####.", "#######", ".......", "#######", "#######",
];
pub const STAR: &[&str] = &[
    "...#...", "...#...", "#######", ".#####.", "..###..", ".##.##.", ".#...#.",
];
pub const DOWN: &[&str] = &["#####", ".###.", "..#.."];
/// Opens the menus.
pub const MENU: &[&str] = &["#######", ".......", "#######", ".......", "#######"];
pub const MINIMIZE: &[&str] = &[".....", ".....", ".....", ".....", "#####"];
/// Where a window is held to resize it.
pub const GRIP: &[&str] = &[
    "......#", ".....#.", "....#..", "...#..#", "..#..#.", ".#..#..", "#..#..#",
];
pub const GRIP_LEFT: &[&str] = &[
    "#......", ".#.....", "..#....", "#..#...", ".#..#..", "..#..#.", "#..#..#",
];
/// Smaller, to fit next to the title bar.
pub const GRIP_ABOVE: &[&str] = &["#..#.", ".#..#", "..#..", "...#.", "....#"];
pub const CLOSE: &[&str] = &["#...#", ".#.#.", "..#..", ".#.#.", "#...#"];

pub fn dot(window: &mut Window, at: Point<Pixels>, x: f32, y: f32, w: f32, h: f32, color: u32) {
    let origin = point(at.x + px(x * SCALE), at.y + px(y * SCALE));
    window.paint_quad(fill(
        Bounds::new(origin, size(px(w * SCALE), px(h * SCALE))),
        rgb(color),
    ));
}

/// Linux can make a window larger than what is in it.
pub fn behind<T: Styled>(window: T) -> T {
    window.bg(rgb(PANEL))
}

/// A raised or sunken panel. Fills its parent.
pub fn bevel(raised: bool, face: u32) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = bounds.origin;
            let (w, h) = (
                f32::from(bounds.size.width) / SCALE,
                f32::from(bounds.size.height) / SCALE,
            );
            let (top, bottom) = if raised { (LIGHT, DARK) } else { (DARK, LIGHT) };
            dot(window, at, 0., 0., w, h, bottom);
            dot(window, at, 0., 0., w - 1., h - 1., top);
            dot(window, at, 1., 1., w - 2., h - 2., face);
        },
    )
    .absolute()
    .size_full()
}

/// A bitmap in the middle of its parent.
pub fn icon(rows: &'static [&'static str], color: u32) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let space =
                |all: Pixels, used: usize| ((f32::from(all) / SCALE - used as f32) / 2.).floor();
            let left = space(bounds.size.width, rows[0].len());
            let top = space(bounds.size.height, rows.len());
            for (y, row) in rows.iter().enumerate() {
                for (x, _) in row.bytes().enumerate().filter(|(_, on)| *on == b'#') {
                    let (x, y) = (left + x as f32, top + y as f32);
                    dot(window, bounds.origin, x, y, 1., 1., color);
                }
            }
        },
    )
    .absolute()
    .size_full()
}

/// The lines either side of the name in the title bar.
pub fn stripes() -> Canvas<()> {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            let w = f32::from(bounds.size.width) / SCALE;
            for y in [0., 3.] {
                dot(window, bounds.origin, 0., y, w, 1., GOLD);
                dot(window, bounds.origin, 0., y + 1., w, 1., DARK);
            }
        },
    )
    .absolute()
    .size_full()
}

/// The colors of a cover, a block each.
pub struct Picture(Vec<u32>);

pub const PICTURE: u32 = 48;
/// Covers from Spotify are 640 wide.
const LARGEST: u32 = 3_000;

impl Picture {
    /// Slow for a large picture, so not for a thread that must answer.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let bytes = std::io::Cursor::new(bytes);
        let mut file = image::ImageReader::new(bytes).with_guessed_format().ok()?;
        // A small file can hold a huge picture.
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(LARGEST);
        limits.max_image_height = Some(LARGEST);
        limits.max_alloc = Some(u64::from(LARGEST * LARGEST * 4));
        file.limits(limits);
        let picture = file.decode().ok()?.to_rgb8();
        let small = image::imageops::thumbnail(&picture, PICTURE, PICTURE);
        // Few colors, as if the screen had no more.
        let level = |value: u8| (u32::from(value) * 7 + 127) / 255 * 255 / 7;
        let color = |pixel: &image::Rgb<u8>| {
            let [r, g, b] = pixel.0.map(level);
            r << 16 | g << 8 | b
        };
        Some(Self(small.pixels().map(color).collect()))
    }
}

/// A picture in the top left corner of its parent.
pub fn picture(picture: Arc<Picture>) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for (y, row) in picture.0.chunks(PICTURE as usize).enumerate() {
                let mut x = 0;
                for run in row.chunk_by(|a, b| a == b) {
                    let width = run.len() as f32;
                    dot(window, bounds.origin, x as f32, y as f32, width, 1., run[0]);
                    x += run.len();
                }
            }
        },
    )
    .absolute()
    .size_full()
}

/// Which of the seven bars are lit: top, upper left, upper right, middle,
/// lower left, lower right, bottom.
fn segments(digit: char) -> [bool; 7] {
    let lit = match digit {
        '0' => 0b1110111,
        '1' => 0b0010010,
        '2' => 0b1011101,
        '3' => 0b1011011,
        '4' => 0b0111010,
        '5' => 0b1101011,
        '6' => 0b1101111,
        '7' => 0b1010010,
        '8' => 0b1111111,
        '9' => 0b1111011,
        '-' => 0b0001000,
        _ => 0,
    };
    std::array::from_fn(|bar| lit & (1 << (6 - bar)) != 0)
}

/// A clock like `-3:07`, right-aligned in its parent.
pub fn clock(text: String) -> Canvas<()> {
    const BARS: [(f32, f32, f32, f32); 7] = [
        (1., 0., 7., 1.),
        (0., 1., 1., 5.),
        (8., 1., 1., 5.),
        (1., 6., 7., 1.),
        (0., 7., 1., 5.),
        (8., 7., 1., 5.),
        (1., 12., 7., 1.),
    ];
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut x = f32::from(bounds.size.width) / SCALE;
            for digit in text.chars().rev() {
                x -= if digit == ':' { 5. } else { 11. };
                if digit == ':' {
                    for y in [3., 8.] {
                        dot(window, bounds.origin, x + 1., y, 2., 2., GREEN);
                    }
                    continue;
                }
                for ((left, top, w, h), lit) in BARS.into_iter().zip(segments(digit)) {
                    if lit || digit != '-' {
                        let color = if lit { GREEN } else { DIM };
                        dot(window, bounds.origin, x + left, top, w, h, color);
                    }
                }
            }
        },
    )
    .absolute()
    .size_full()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A PNG file: a bright disc that fades into blue.
    pub fn cover() -> Vec<u8> {
        let picture = image::RgbImage::from_fn(300, 300, |x, y| {
            let far = (x as f32 - 150.).hypot(y as f32 - 150.) / 212.;
            let shade = |bright: f32, dark: f32| (bright + (dark - bright) * far) as u8;
            image::Rgb([shade(255., 0.), shade(240., 20.), shade(200., 90.)])
        });
        let mut file = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut file, image::ImageFormat::Png)
            .unwrap();
        file.into_inner()
    }

    #[test]
    fn a_picture_has_few_colors() {
        let Picture(blocks) = Picture::read(&cover()).unwrap();
        assert_eq!(blocks.len(), (PICTURE * PICTURE) as usize);
        let levels = |shift: u32| blocks.iter().map(move |color| color >> shift & 0xff);
        assert!(levels(0)
            .chain(levels(8))
            .all(|level| (0..8).any(|at| at * 255 / 7 == level)));
        assert!(
            blocks[0] < blocks[blocks.len() / 2 + 24],
            "darker at the edge"
        );
    }

    #[test]
    fn a_huge_picture_in_a_small_file_is_not_read() {
        let mut file = std::io::Cursor::new(Vec::new());
        image::GrayImage::new(LARGEST + 1, 10)
            .write_to(&mut file, image::ImageFormat::Png)
            .unwrap();
        assert!(Picture::read(file.get_ref()).is_none());
    }
}
