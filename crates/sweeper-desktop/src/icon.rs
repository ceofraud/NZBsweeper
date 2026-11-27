//! The app icon, drawn in code so the window icon, the Windows .exe/.ico, the Linux PNGs and the
//! macOS .icns all come from one place: a down arrow built from white tiles, the way a file is built
//! from Usenet articles, on a violet plate. One amber tile is the block that PAR2 repaired.
//! `cargo run -p sweeper-desktop --example icons` writes the packaging files from it.

/// The shape behind the arrow.
#[derive(Clone, Copy, PartialEq)]
pub enum Plate {
    /// A disc filling the whole canvas: the window icon, Windows and Linux.
    Disc,
    /// Apple's rounded square with its margin (824 of 1024 px, corner radius 185 px). macOS 26 shrinks
    /// an icon of any other shape onto a grey tile in the Dock, ⌘Tab and Finder. Only the packaging
    /// example (examples/icons.rs) draws it; the app leaves the macOS icon to the bundle.
    #[allow(dead_code)]
    MacOS,
}

/// Straight (not premultiplied) RGBA, `size`×`size`.
pub fn rgba(size: u32, plate: Plate) -> Vec<u8> {
    const SAMPLES: u32 = 4; // 4×4 supersampling keeps the 16 px icon legible
    const WHITE: [f32; 3] = [255.0, 255.0, 255.0];
    const AMBER: [f32; 3] = [255.0, 181.0, 71.0];
    let size_f = size as f32;
    // The margin around the plate as a fraction of the canvas.
    let inset = if plate == Plate::MacOS { 100.0 / 1024.0 } else { 0.0 };
    // The shapes are laid out on a 128-unit canvas, centered on (0, 0).
    let scale = 128.0 / (size_f * (1.0 - 2.0 * inset));
    // Below about 24 px a gap between tiles is under half a pixel and only blurs the arrow into grey,
    // so the tiles close up into one solid arrow there.
    let solid = scale >= 5.0;
    let mut out = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            // Diagonal gradient from a light violet (top left) to a deep one (bottom right).
            let t = ((x + y) as f32 / (2.0 * size_f)).clamp(0.0, 1.0);
            let violet = [123.0 - 71.0 * t, 107.0 - 75.0 * t, 255.0 - 79.0 * t];
            let (mut covered, mut sum) = (0.0f32, [0.0f32; 3]);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = (x as f32 + (sx as f32 + 0.5) / SAMPLES as f32 - size_f / 2.0) * scale;
                    let py = (y as f32 + (sy as f32 + 0.5) / SAMPLES as f32 - size_f / 2.0) * scale;
                    let on_plate = match plate {
                        Plate::Disc => px * px + py * py <= 62.0 * 62.0,
                        Plate::MacOS => rounded_rect(px, py, 64.0, 64.0, 128.0 * 185.0 / 824.0),
                    };
                    if !on_plate {
                        continue;
                    }
                    covered += 1.0;
                    let color = match shape(px, py, solid) {
                        Some(Fill::White) => WHITE,
                        Some(Fill::Amber) => AMBER,
                        None => violet,
                    };
                    (0..3).for_each(|c| sum[c] += color[c]);
                }
            }
            let i = ((y * size + x) * 4) as usize;
            if covered > 0.0 {
                for c in 0..3 {
                    out[i + c] = (sum[c] / covered).round() as u8;
                }
            }
            out[i + 3] = (covered / (SAMPLES * SAMPLES) as f32 * 255.0).round() as u8;
        }
    }
    out
}

enum Fill {
    White,
    Amber,
}

/// Tile size and pitch (tile plus gap) in 128-unit coordinates.
const TILE: f32 = 12.0;
const PITCH: f32 = 15.0;
/// Rows from the top of the shaft to the tip, as (top edge, columns). Columns are counted from the
/// middle one (0); the arrow is three tiles of shaft, then a head of five, three and one.
const ROWS: [(f32, &[i32]); 6] = [
    (-50.0, &[0]),
    (-35.0, &[0]),
    (-20.0, &[0]),
    (-5.0, &[-2, -1, 0, 1, 2]),
    (10.0, &[-1, 0, 1]),
    (25.0, &[0]),
];
/// The repaired tile: the head's widest row, one right of the middle.
const REPAIRED: (usize, i32) = (3, 1);

/// What covers the point, in 128-unit coordinates: a tile, the bar under the arrow, or nothing. With
/// `solid`, each tile grows by half a gap on every side and loses its rounding, so neighbors touch.
fn shape(x: f32, y: f32, solid: bool) -> Option<Fill> {
    let (half, radius) = if solid { (PITCH / 2.0, 0.0) } else { (TILE / 2.0, 2.5) };
    if y > 43.0 && y < 49.0 && rounded_rect(x, y - 46.0, 34.0, 3.0, 3.0) {
        return Some(Fill::White);
    }
    for (row, &(top, columns)) in ROWS.iter().enumerate() {
        let mid = top + TILE / 2.0;
        if (y - mid).abs() > half {
            continue;
        }
        for &col in columns {
            let cx = col as f32 * PITCH;
            if rounded_rect(x - cx, y - mid, half, half, radius) {
                return Some(if (row, col) == REPAIRED { Fill::Amber } else { Fill::White });
            }
        }
    }
    None
}

/// Whether (x, y), relative to the center, lies in a rectangle with half sizes `hw`×`hh` and corner radius `r`.
fn rounded_rect(x: f32, y: f32, hw: f32, hh: f32, r: f32) -> bool {
    let (dx, dy) = (x.abs() - (hw - r), y.abs() - (hh - r));
    if dx <= 0.0 || dy <= 0.0 {
        return x.abs() <= hw && y.abs() <= hh;
    }
    dx * dx + dy * dy <= r * r
}
