//! Pictures as brushes for AI clients: white paints, black leaves the ground as it is.
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use serde_json::{Value, json};

use super::{holds, png, query};
use crate::mcp::Answer;

const MOST: usize = 64;
const MOST_SIDE: u32 = 4096;

/// What a call says about its masks.
pub(super) fn fields(own: &mut serde_json::Map<String, Value>) {
    own.insert("mask".into(), json!({"type": ["string", "array"], "items": {"type": "string"},
        "description": "Instead of points: a name from list_masks or the full path of a greyscale picture, white is full strength, black nothing. A list is used in turn. Needs stamps"}));
    own.insert("stamps".into(), json!({"type": "array", "minItems": 1, "maxItems": MOST,
        "items": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 5},
        "description": "Where the mask goes: [x, z, length, turn, width] of each. x, z is its middle; length in metres from its left to its right; \
            turn in degrees, 0 points its right side along +x and 90 along +z, default 0; width default as in the picture, negative mirrors it"}));
}

/// The fields of a tool, and those of masks.
pub(super) fn with(mut own: Value) -> Value {
    fields(own.as_object_mut().unwrap());
    own
}

/// A picture as shares from 0 to 1.
pub(super) struct Mask { wide: usize, high: usize, shares: Vec<f32> }

impl Mask {
    fn load(path: &Path) -> Result<Self, String> {
        let bad = |e: String| format!("Mask {} cannot be read: {e}", path.display());
        let mut reader = image::ImageReader::open(path).map_err(|e| bad(e.to_string()))?.with_guessed_format().map_err(|e| bad(e.to_string()))?;
        let mut limits = image::Limits::default();
        (limits.max_image_width, limits.max_image_height) = (Some(MOST_SIDE), Some(MOST_SIDE));
        reader.limits(limits);
        let picture = reader.decode().map_err(|e| bad(e.to_string()))?;
        let (wide, high) = (picture.width() as usize, picture.height() as usize);
        // Shapes on a clear ground count as well as grey ones.
        let shares = picture.to_luma_alpha32f().pixels().map(|p| (p.0[0] * p.0[1]).clamp(0.0, 1.0)).collect();
        Ok(Self { wide, high, shares })
    }

    /// `at` runs from 0 to 1 over the picture; nothing lies beyond it.
    fn at(&self, at: Vec2) -> f32 {
        if at.min_element() < 0.0 || at.max_element() > 1.0 { return 0.0; }
        let spot = (at * Vec2::new(self.wide as f32, self.high as f32) - 0.5).max(Vec2::ZERO);
        let (x, y) = (spot.x as usize, spot.y as usize);
        let part = spot.fract();
        let get = |x: usize, y: usize| self.shares[y.min(self.high - 1) * self.wide + x.min(self.wide - 1)];
        let (above, below) = (get(x, y).lerp(get(x + 1, y), part.x), get(x, y + 1).lerp(get(x + 1, y + 1), part.x));
        above.lerp(below, part.y)
    }
}

struct Stamp { mask: usize, middle: Vec2, along: Vec2, size: Vec2, reach: Vec2 }

/// Masks laid on the ground.
pub(super) struct Stamps { masks: Vec<Mask>, stamps: Vec<Stamp> }

impl Stamps {
    pub(super) fn read(args: &Value) -> Result<Self, String> {
        let names: Vec<&str> = match &args["mask"] {
            Value::String(name) => vec![name],
            Value::Array(names) if (1..=MOST).contains(&names.len()) =>
                names.iter().map(|n| n.as_str().ok_or("mask has to be a name or a list of names")).collect::<Result<_, _>>()?,
            _ => return Err("mask has to be a name or a list of names".into()),
        };
        let places = args["stamps"].as_array().filter(|s| (1..=MOST).contains(&s.len()))
            .ok_or(format!("stamps is missing: 1 to {MOST} of [x, z, length, turn, width]"))?;
        let masks = names.iter().map(|name| Mask::load(&find(name)?)).collect::<Result<Vec<_>, _>>()?;
        let stamps = places.iter().enumerate().map(|(n, place)| {
            let bad = || format!("Stamp {} has to be [x, z, length, turn, width], length and width 2 to 2000", n + 1);
            let numbers: Vec<f32> = place.as_array().into_iter().flatten().filter_map(Value::as_f64).map(|v| v as f32).collect();
            if !(3..=5).contains(&numbers.len()) || Some(numbers.len()) != place.as_array().map(Vec::len)
                || numbers.iter().any(|v| v.is_nan() || v.abs() >= 1e6) { return Err(bad()); }
            let mask = n % masks.len();
            let length = numbers[2];
            let width = numbers.get(4).copied().unwrap_or(length * masks[mask].high as f32 / masks[mask].wide as f32);
            if !(2.0..=2000.0).contains(&length) || !(2.0..=2000.0).contains(&width.abs()) { return Err(bad()); }
            let along = Vec2::from_angle(numbers.get(3).copied().unwrap_or(0.0).to_radians());
            let size = Vec2::new(length, width);
            let half = size.abs() / 2.0;
            let reach = along.abs() * half.x + along.perp().abs() * half.y;
            Ok(Stamp { mask, middle: Vec2::new(numbers[0], numbers[1]), along, size, reach })
        }).collect::<Result<_, String>>()?;
        Ok(Self { masks, stamps })
    }

    pub(super) fn first(&self) -> Vec2 { self.stamps[0].middle }

    pub(super) fn range(&self) -> (Vec2, Vec2) {
        self.stamps.iter().fold((Vec2::MAX, Vec2::MIN), |(low, high), s| (low.min(s.middle - s.reach), high.max(s.middle + s.reach)))
    }

    /// Where stamps overlap, the stronger one counts.
    pub(super) fn share(&self, at: Vec2) -> f32 {
        self.stamps.iter().filter(|s| (at - s.middle).abs().cmple(s.reach).all()).map(|s| {
            let from = at - s.middle;
            self.masks[s.mask].at(Vec2::new(from.dot(s.along), from.dot(s.along.perp())) / s.size + 0.5)
        }).fold(0.0, f32::max)
    }
}

/// The masks that come with the editor, then those of the user's stamp folder.
fn all() -> Vec<PathBuf> {
    let mut found: Vec<_> = own_folder().and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))).collect();
    found.sort();
    found.extend(crate::shaping::stamp_images());
    found
}

fn own_folder() -> Option<PathBuf> {
    std::env::current_exe().ok()?.ancestors().map(|f| f.join("assets").join("masks")).find(|f| f.is_dir())
}

fn name_of(path: &Path) -> String { path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }

fn find(name: &str) -> Result<PathBuf, String> {
    let path = Path::new(name);
    if path.is_absolute() {
        return if path.is_file() { Ok(path.to_owned()) } else { Err(format!("There is no picture {name}")) };
    }
    all().into_iter().find(|p| name_of(p).eq_ignore_ascii_case(name)).ok_or_else(|| format!("There is no mask {name}; list_masks shows them"))
}

/// The names, and a picture of the first ones.
pub(super) fn show(args: &Value) -> Answer {
    const SIDE: u32 = 128;
    const SHOWN: usize = 48;
    let found: Vec<_> = all().into_iter().filter(|p| holds(&name_of(p), query(args))).collect();
    if found.is_empty() { return Err("No mask has such a name".into()); }
    let shown = &found[..found.len().min(SHOWN)];
    let mut sheet = image::RgbImage::from_pixel(shown.len().min(8) as u32 * (SIDE + 4) - 4,
        (shown.len() as u32).div_ceil(8) * (SIDE + 4) - 4, image::Rgb([70, 90, 160]));
    for (n, path) in shown.iter().enumerate() {
        let Ok(mask) = Mask::load(path) else { continue };
        let (left, top) = (n as u32 % 8 * (SIDE + 4), n as u32 / 8 * (SIDE + 4));
        for y in 0..SIDE { for x in 0..SIDE {
            let share = mask.at((Vec2::new(x as f32, y as f32) + 0.5) / SIDE as f32);
            sheet.put_pixel(left + x, top + y, image::Rgb([(share * 255.0) as u8; 3]));
        } }
    }
    let mut answer = png(&sheet)?;
    answer.push(json!({"type": "text", "text": json!({"masks": found.iter().map(|p| name_of(p)).collect::<Vec<_>>(),
        "shown": shown.len(), "in_a_row": 8}).to_string()}));
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture, 40 by 20, white in its right half and in its upper half grey.
    fn picture(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("paraworld-mask-{name}-{}.png", std::process::id()));
        image::GrayImage::from_fn(40, 20, |x, y| image::Luma([if x < 20 { 0 } else if y < 10 { 128 } else { 255 }])).save(&path).unwrap();
        path
    }

    #[test]
    fn a_mask_turns_stretches_and_mirrors() {
        let path = picture("turn");
        let read = |stamp: Value| Stamps::read(&json!({"mask": path.to_str(), "stamps": [stamp]})).unwrap();
        let plain = read(json!([100, 50, 40]));
        assert_eq!(plain.range(), (Vec2::new(80.0, 40.0), Vec2::new(120.0, 60.0)), "the width follows the picture");
        assert_eq!((plain.share(Vec2::new(90.0, 55.0)), plain.share(Vec2::new(110.0, 55.0))), (0.0, 1.0));
        assert!((plain.share(Vec2::new(110.0, 45.0)) - 0.5).abs() < 0.01);
        assert_eq!(plain.share(Vec2::new(121.0, 55.0)), 0.0);
        // Its right side to +z, what lay below then lies to -x.
        let turned = read(json!([100, 50, 40, 90]));
        assert!(turned.share(Vec2::new(95.0, 60.0)) > 0.99 && turned.share(Vec2::new(95.0, 40.0)) < 0.01);
        assert!((turned.share(Vec2::new(105.0, 60.0)) - 0.5).abs() < 0.01);
        let mirrored = read(json!([100, 50, 40, 0, -60]));
        assert!(mirrored.share(Vec2::new(110.0, 30.0)) > 0.99 && (mirrored.share(Vec2::new(110.0, 70.0)) - 0.5).abs() < 0.01);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn wrong_masks_and_stamps_are_told() {
        let path = picture("wrong");
        for stamps in [json!([]), json!([[1, 2]]), json!([[1, 2, 0]]), json!([[1, 2, 5, "a"]]), json!([[1, 2, 5, 0, 5000]]), Value::Null] {
            assert!(Stamps::read(&json!({"mask": path.to_str(), "stamps": stamps})).is_err(), "{stamps}");
        }
        assert!(Stamps::read(&json!({"mask": "no such mask", "stamps": [[0, 0, 10]]})).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_masks_of_the_editor_are_found_and_shown() {
        assert!(all().len() >= 54);
        assert!(find("faecher_1").is_ok() && show(&json!({"query": "zug"})).unwrap().len() == 2);
    }
}
