//! Everything drawn by hand, in skin pixels.
use crate::player::SCALE;
use gpui::{canvas, fill, point, prelude::*, px, rgb, size, Bounds, Canvas, Pixels, Point, Window};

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
pub const MINIMIZE: &[&str] = &[".....", ".....", ".....", ".....", "#####"];
pub const CLOSE: &[&str] = &["#...#", ".#.#.", "..#..", ".#.#.", "#...#"];

fn dot(window: &mut Window, at: Point<Pixels>, x: f32, y: f32, w: f32, h: f32, color: u32) {
    let origin = point(at.x + px(x * SCALE), at.y + px(y * SCALE));
    window.paint_quad(fill(
        Bounds::new(origin, size(px(w * SCALE), px(h * SCALE))),
        rgb(color),
    ));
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
