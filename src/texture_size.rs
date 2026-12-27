//! Texture size painted on the ground, for `.ParaT` maps only: every ground texel draws the
//! textures on it a quarter to ten times as large. Each texel keeps its own size and neighbours
//! are blended, so small grass can lie right beside large grass and nothing is stretched.
//!
//! In memory the step travels in the alpha of the ground colour, so undo, copies and
//! neighbouring tiles carry it along. That alpha holds WildStar's 4-bit value twice (n * 17);
//! the step changes the lower half, so an untouched alpha always means "no change".
//! The working AREA keeps the steps in a chunk of its own that game files never have.
use bevy::prelude::Vec2;
use wildstar_formats::area::RawArea;
use crate::terrain_tools::{NoiseKind, noise};

/// How large each step draws the textures. The first eight are the ones of Terrain3D's control
/// map; 8 is never stored, an alpha of 128 would look like it. The same list is in `terrain_splat.wesl`,
/// `tools/parat.py` and the Godot importer.
pub const SIZES: [f32; 16] = [1.0, 1.25, 1.0 / 0.6, 2.5, 5.0, 0.625, 1.0 / 1.4, 1.0 / 1.2,
    1.0, 0.25, 0.35, 0.5, 2.0, 3.5, 7.0, 10.0];
/// The steps from the smallest to the largest.
pub const ORDER: [u8; 15] = [9, 10, 11, 5, 6, 7, 0, 1, 2, 12, 3, 13, 4, 14, 15];
/// Terrain3D's names of the first eight steps, still understood from AI clients.
pub const PERCENT: [i32; 8] = [0, 20, 40, 60, 80, -60, -40, -20];
pub const SIDE: usize = 1024;
const CHUNK: &[u8; 4] = b"LCST";

pub fn of(alpha: u8) -> u8 { let step = ((alpha >> 4) ^ alpha) & 15; if step == 8 { 0 } else { step } }
pub fn with(alpha: u8, step: u8) -> u8 { (alpha & 0xF0) | ((alpha >> 4) ^ (step & 15)) }

/// Only own maps can hold it; the game knows no such thing.
pub fn allowed() -> bool { crate::own_materials::folder().is_some() }

/// The steps of a tile, one byte per ground texel, row by row.
pub fn read(area: &RawArea) -> Option<&[u8]> {
    area.chunks.iter().find(|c| &c.id == CHUNK).map(|c| c.data.as_slice()).filter(|d| d.len() == SIDE * SIDE)
}

/// The step at a sample of a cell; its 65th row and column belong to the next cell.
pub fn at(steps: Option<&[u8]>, cell: usize, x: usize, z: usize) -> u8 {
    let (x, z) = ((cell % 16 * 64 + x).min(SIDE - 1), (cell / 16 * 64 + z).min(SIDE - 1));
    steps.map_or(0, |s| s[z * SIDE + x] & 15)
}

/// The file with these steps instead of those it had.
pub fn store(bytes: &[u8], steps: &[u8]) -> Result<Vec<u8>, String> {
    let area = RawArea::from_bytes(bytes.to_vec())?;
    let mut out = bytes.to_vec();
    if let Some(old) = area.chunks.iter().find(|c| &c.id == CHUNK) {
        out.drain(old.file_offset..old.file_offset + 8 + old.data.len());
    }
    if steps.iter().any(|&s| s != 0) {
        out.extend(CHUNK);
        out.extend((steps.len() as u32).to_le_bytes());
        out.extend(steps);
    }
    Ok(out)
}

fn rank(step: u8) -> usize { ORDER.iter().position(|&s| s == step).unwrap_or(6) }

/// The step that draws nearest to `size` times as large.
pub fn nearest(size: f32) -> u8 {
    let off = |s: u8| (SIZES[s as usize] / size.max(0.001)).ln().abs();
    ORDER.into_iter().min_by(|&a, &b| off(a).total_cmp(&off(b))).unwrap_or(0)
}

/// What the brush lays down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Brush {
    pub step: u8,
    /// A second size: patches of both lie side by side, every so many metres.
    pub mix: Option<(u8, u16)>,
    /// Sizes in between lead from one to the other; otherwise they meet directly.
    pub soft: bool,
    /// Only where this texture is the strongest.
    pub only: Option<u32>,
}

impl Default for Brush {
    fn default() -> Self { Self { step: nearest(0.5), mix: None, soft: true, only: None } }
}

impl Brush {
    pub const CLEAR: Self = Self { step: 0, mix: None, soft: false, only: None };

    /// The step at a world position, the same for every tile and every stroke.
    pub fn wanted(&self, at: Vec2) -> u8 {
        let Some((other, metres)) = self.mix else { return self.step };
        let share = (0.5 + noise(at, f32::from(metres), NoiseKind::Fbm) * 1.6).clamp(0.0, 1.0);
        if self.soft { between(self.step, other, share) } else if share < 0.5 { self.step } else { other }
    }

    /// The step after a dab of this strength; `before` lay there when the stroke began, `now` lies there.
    pub fn dab(&self, at: Vec2, before: u8, now: u8, strength: f32) -> u8 {
        let goal = self.wanted(at);
        if !self.soft { return if strength >= 0.5 { goal } else { now }; }
        let next = between(before, goal, (strength * 1.5).min(1.0));
        // A second dab never takes back what the first one did.
        if rank(next).abs_diff(rank(goal)) < rank(now).abs_diff(rank(goal)) { next } else { now }
    }
}

fn between(a: u8, b: u8, share: f32) -> u8 {
    let (a, b) = (rank(a) as f32, rank(b) as f32);
    ORDER[(a + (b - a) * share).round() as usize]
}

pub fn label(step: u8) -> String {
    let text = format!("{:.2}", SIZES[step as usize]);
    format!("{}x", text.trim_end_matches('0').trim_end_matches('.'))
}

/// Chooser of the brush; `texture` is the one picked for painting.
pub fn picker(ui: &mut bevy_egui::egui::Ui, brush: &mut Brush, texture: Option<u32>) {
    use bevy_egui::egui;
    let slider = |ui: &mut egui::Ui, step: &mut u8, text: &str| {
        let mut at = rank(*step);
        if ui.add(egui::Slider::new(&mut at, 0..=ORDER.len() - 1).text(text)
            .custom_formatter(|v, _| label(ORDER[(v as usize).min(ORDER.len() - 1)]))
            .custom_parser(|t| t.trim().trim_end_matches('x').parse::<f32>().ok().map(|v| rank(nearest(v)) as f64))).changed() {
            *step = ORDER[at];
        }
    };
    ui.horizontal_wrapped(|ui| for (text, size) in [("Tiny", 0.25), ("Small", 0.5), ("Normal", 1.0), ("Large", 2.0), ("Huge", 5.0)] {
        ui.selectable_value(&mut brush.step, nearest(size), text);
    });
    slider(ui, &mut brush.step, "Texture size");
    let mut mixed = brush.mix.is_some();
    if ui.checkbox(&mut mixed, "Mix with a second size").on_hover_text(
        "Lays patches of both sizes side by side. With a large brush this spreads them over the whole map.").changed() {
        brush.mix = mixed.then_some((nearest(2.0), 20));
    }
    if let Some((other, metres)) = &mut brush.mix {
        slider(ui, other, "Second size");
        ui.add(egui::Slider::new(metres, 3..=200).logarithmic(true).suffix(" m").text("Patches"));
    }
    ui.checkbox(&mut brush.soft, "Soft edge").on_hover_text(
        "Leads to the new size through the sizes in between. Off: both sizes meet directly.");
    let mut only = brush.only.is_some();
    if ui.add_enabled(texture.is_some() || only, egui::Checkbox::new(&mut only, "Only on the chosen texture"))
        .on_hover_text("Leaves the ground alone where another texture is stronger. Choose the texture under Textures.").changed() {
        brush.only = only.then_some(texture).flatten();
    } else if only { brush.only = texture.or(brush.only); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_alpha_means_no_change() {
        for n in 0..16u8 {
            assert_eq!(of(n * 17), 0);
            for s in ORDER {
                let changed = with(n * 17, s);
                assert_eq!((of(changed), changed >> 4), (s, n));
                assert_eq!(with(changed, 0), n * 17);
            }
        }
        assert_eq!(of(128), 0);
    }

    #[test]
    fn sizes_are_in_order_and_found() {
        assert!(ORDER.windows(2).all(|w| SIZES[w[0] as usize] < SIZES[w[1] as usize]));
        for s in ORDER { assert_eq!(nearest(SIZES[s as usize]), s); }
        assert_eq!((label(0), label(9), label(12)), ("1x".into(), "0.25x".into(), "2x".into()));
        // Terrain3D's own steps: 0.5 is its neutral value.
        for (s, percent) in PERCENT.iter().enumerate() {
            assert!((1.0 / SIZES[s] - (1.0 - *percent as f32 / 100.0)).abs() < 1e-5);
        }
    }

    #[test]
    fn dabs_are_soft_or_sharp_and_never_go_back() {
        let at = Vec2::new(3.0, 4.0);
        let large = nearest(5.0);
        let mut brush = Brush { step: large, mix: None, soft: false, only: None };
        assert_eq!((brush.dab(at, 0, 0, 0.4), brush.dab(at, 0, 0, 0.6)), (0, large));
        brush.soft = true;
        let half = brush.dab(at, 0, 0, 0.3);
        assert!(SIZES[half as usize] > 1.0 && SIZES[half as usize] < 5.0);
        assert_eq!(brush.dab(at, 0, half, 0.3), half);
        assert_eq!(brush.dab(at, 0, half, 0.1), half);
        assert_eq!(brush.dab(at, 0, half, 1.0), large);
    }

    #[test]
    fn a_mix_holds_both_sizes() {
        let (small, large) = (nearest(0.5), nearest(2.5));
        let mut brush = Brush { step: small, mix: Some((large, 20)), soft: false, only: None };
        let spots: Vec<Vec2> = (0..4000).map(|i| Vec2::new((i % 80) as f32 * 3.0, (i / 80) as f32 * 3.0)).collect();
        let smalls = spots.iter().filter(|p| brush.wanted(**p) == small).count();
        assert!((1000..3000).contains(&smalls), "{smalls} of 4000");
        brush.soft = true;
        let kinds: std::collections::BTreeSet<u8> = spots.iter().map(|p| brush.wanted(*p)).collect();
        assert_eq!(kinds.len(), rank(large) - rank(small) + 1);
    }

    #[test]
    fn steps_live_in_a_chunk_of_their_own() {
        let plain = wildstar_formats::area::builder::AreaBuilder::flat(0.0, 0).build().unwrap();
        let mut steps = vec![0; SIDE * SIDE];
        steps[70 * SIDE + 64] = 7;
        let with_steps = store(&plain, &steps).unwrap();
        let area = RawArea::from_bytes(with_steps.clone()).unwrap();
        assert_eq!(read(&area), Some(steps.as_slice()));
        // Cell 17 starts at 64, 64; the last column of cell 16 is its first.
        assert_eq!((at(read(&area), 17, 0, 6), at(read(&area), 16, 64, 6)), (7, 7));
        // Heights still save around it, and no steps leave no chunk.
        let raised = RawArea::from_bytes(area.with_height_changes(&[(3, 3, 5.0)]).unwrap()).unwrap();
        assert_eq!(read(&raised), Some(steps.as_slice()));
        assert_eq!(store(&with_steps, &vec![0; SIDE * SIDE]).unwrap(), plain);
    }
}
