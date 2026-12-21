//! Heights of one tile as a 257x257 image: 16 bit PNG, or raw little endian
//! words. Black is `low`, white is `high`, one pixel per 2 m vertex.
use std::path::Path;

pub const SIDE: usize = 257;

pub fn export(path: &Path, heights: &[f32], low: f32, high: f32) -> Result<(), String> {
    if heights.len() != SIDE * SIDE { return Err("The tile has no complete height grid".into()); }
    let span = (high - low).max(0.001);
    let words: Vec<u16> = heights.iter()
        .map(|h| (((h - low) / span).clamp(0.0, 1.0) * 65535.0).round() as u16).collect();
    if is_raw(path) {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        return std::fs::write(path, bytes).map_err(|e| e.to_string());
    }
    image::ImageBuffer::<image::Luma<u16>, _>::from_raw(SIDE as u32, SIDE as u32, words)
        .ok_or("Image size mismatch")?
        .save_with_format(path, image::ImageFormat::Png).map_err(|e| e.to_string())
}

/// Heights of an image of any square size, resampled to the tile.
pub fn import(path: &Path, low: f32, high: f32) -> Result<Vec<f32>, String> {
    let (width, height, words) = if is_raw(path) {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let side = ((bytes.len() / 2) as f64).sqrt() as usize;
        if side < 2 || side * side * 2 != bytes.len() {
            return Err("A raw heightmap must hold a square of 16 bit values".into());
        }
        (side, side, bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>())
    } else {
        let image = image::open(path).map_err(|e| e.to_string())?.into_luma16();
        (image.width() as usize, image.height() as usize, image.into_raw())
    };
    if width < 2 || height < 2 { return Err("The image is too small".into()); }
    let at = |x: usize, z: usize| f32::from(words[z * width + x]) / 65535.0;
    Ok((0..SIDE * SIDE).map(|i| {
        let x = (i % SIDE) as f32 / 256.0 * (width - 1) as f32;
        let z = (i / SIDE) as f32 / 256.0 * (height - 1) as f32;
        let (x0, z0) = ((x as usize).min(width - 2), (z as usize).min(height - 2));
        let (u, v) = (x - x0 as f32, z - z0 as f32);
        let top = at(x0, z0) * (1.0 - u) + at(x0 + 1, z0) * u;
        let bottom = at(x0, z0 + 1) * (1.0 - u) + at(x0 + 1, z0 + 1) * u;
        low + (top * (1.0 - v) + bottom * v) * (high - low)
    }).collect())
}

fn is_raw(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("raw") || e.eq_ignore_ascii_case("r16"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_and_raw_come_back_within_a_step() {
        let heights: Vec<f32> = (0..SIDE * SIDE).map(|i| (i % 500) as f32 * 0.25 - 40.0).collect();
        for name in ["paraworld-height.png", "paraworld-height.r16"] {
            let path = std::env::temp_dir().join(format!("{}-{name}", std::process::id()));
            export(&path, &heights, -100.0, 100.0).unwrap();
            let back = import(&path, -100.0, 100.0).unwrap();
            std::fs::remove_file(&path).unwrap();
            assert!(heights.iter().zip(&back).all(|(a, b)| (a - b).abs() < 0.01), "{name}");
        }
    }
}
