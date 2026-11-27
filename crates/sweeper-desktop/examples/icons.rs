//! Writes the packaging icons from `src/icon.rs` into `packaging/icons/`:
//! PNGs for Linux (hicolor sizes), `nzbsweeper.ico` for Windows and `NZBsweeper.icns` for macOS (both apps).
//! Run after changing the icon: `cargo run -p sweeper-desktop --example icons`.

#[path = "../src/icon.rs"]
mod icon;

use std::path::{Path, PathBuf};

const LINUX_SIZES: [u32; 7] = [16, 32, 48, 64, 128, 256, 512];
const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
fn png(size: u32, plate: icon::Plate) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(&icon::rgba(size, plate)).expect("png data");
    writer.finish().expect("png finish");
    out
}

/// 32-bit BMP entry: BITMAPINFOHEADER, bottom-up BGRA rows, an all-zero AND mask (alpha masks).
fn bmp(size: u32) -> Vec<u8> {
    let pixels = icon::rgba(size, icon::Plate::Disc);
    let mask_row = size.div_ceil(32) * 4;
    let mut out = Vec::new();
    for v in [40u32, size, size * 2] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    for v in [0u32, size * size * 4 + mask_row * size, 0, 0, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            out.extend_from_slice(&[pixels[i + 2], pixels[i + 1], pixels[i], pixels[i + 3]]);
        }
    }
    out.resize(out.len() + (mask_row * size) as usize, 0);
    out
}

/// BMP entries below 256 px (every reader handles those), a PNG entry at 256 px to keep it small.
fn ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| if s >= 256 { png(s, icon::Plate::Disc) } else { bmp(s) }).collect();
    let mut out = vec![0, 0, 1, 0];
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&size, image) in sizes.iter().zip(&images) {
        let dim = if size >= 256 { 0 } else { size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(image.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += image.len() as u32;
    }
    images.iter().for_each(|i| out.extend_from_slice(i));
    out
}

/// One `ARGB` entry (`ic04` 16 px, `ic05` 32 px): the channels one after another, each packed with
/// the icns run-length scheme. Literal runs only (a count byte `n - 1`, then `n` bytes, n ≤ 128):
/// valid for every reader and small enough at these sizes.
fn argb(size: u32) -> Vec<u8> {
    let pixels = icon::rgba(size, icon::Plate::MacOS);
    let mut out = b"ARGB".to_vec();
    for channel in [3, 0, 1, 2] {
        let bytes: Vec<u8> = pixels.chunks_exact(4).map(|p| p[channel]).collect();
        for run in bytes.chunks(128) {
            out.push((run.len() - 1) as u8);
            out.extend_from_slice(run);
        }
    }
    out
}

/// The same entries `iconutil` writes from an .iconset, so the file can be made on any system.
fn icns() -> Vec<u8> {
    let entries: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"ic04", argb(16)),
        (b"ic11", png(32, icon::Plate::MacOS)),  // 16@2x
        (b"ic05", argb(32)),
        (b"ic12", png(64, icon::Plate::MacOS)),  // 32@2x
        (b"ic07", png(128, icon::Plate::MacOS)),
        (b"ic13", png(256, icon::Plate::MacOS)), // 128@2x
        (b"ic08", png(256, icon::Plate::MacOS)),
        (b"ic14", png(512, icon::Plate::MacOS)), // 256@2x
        (b"ic09", png(512, icon::Plate::MacOS)),
        (b"ic10", png(1024, icon::Plate::MacOS)), // 512@2x
    ];
    let total: usize = 8 + entries.iter().map(|(_, data)| 8 + data.len()).sum::<usize>();
    let mut out = b"icns".to_vec();
    out.extend_from_slice(&(total as u32).to_be_bytes());
    for (kind, data) in &entries {
        out.extend_from_slice(*kind);
        out.extend_from_slice(&((8 + data.len()) as u32).to_be_bytes());
        out.extend_from_slice(data);
    }
    out
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    println!("wrote {}", path.display());
}

fn main() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packaging/icons");
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    for size in LINUX_SIZES {
        write(&dir.join(format!("nzbsweeper-{size}.png")), &png(size, icon::Plate::Disc));
    }
    write(&dir.join("nzbsweeper.ico"), &ico(&ICO_SIZES));
    write(&dir.join("NZBsweeper.icns"), &icns());
}
