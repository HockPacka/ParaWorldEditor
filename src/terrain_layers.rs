//! Non-destructive height layers. An AREA holds only the final heights, so the
//! layers live in a side file next to it (`<tile>.area.layers`). The result is
//! the base, then every visible layer from the bottom up: a sculpt layer adds
//! its offsets, a path layer pulls the ground below it towards its spline.
use std::sync::Arc;

use bevy::prelude::*;

use crate::area_ops::{self, Heights, Key, Op, OpSettings};
use crate::terrain_tools::{self, ToolOptions};

pub const SIDE: usize = 257;
const COUNT: usize = SIDE * SIDE;
const MAGIC: &[u8; 4] = b"GLYR";

#[derive(Clone, PartialEq)]
pub struct PathShape {
    pub points: Vec<Vec3>,
    /// Per point, 0 for `width`.
    pub widths: Vec<f32>,
    pub width: f32,
    pub falloff: f32,
    pub offset: f32,
}

impl PathShape {
    pub fn of(options: &ToolOptions) -> Self {
        Self { points: options.path.clone(), widths: options.path_widths.clone(), width: options.path_width,
            falloff: options.path_falloff, offset: options.path_offset }
    }
    pub fn load_into(&self, options: &mut ToolOptions) {
        options.path = self.points.clone();
        options.path_widths = self.widths.clone();
        options.path_width = self.width;
        options.path_falloff = self.falloff;
        options.path_offset = self.offset;
    }
    /// (weight, height) per vertex of the tile at `origin`.
    fn raster(&self, origin: Vec2) -> Arc<Vec<[f32; 2]>> {
        let samples = terrain_tools::spline(&self.points);
        let widths = terrain_tools::sample_widths(&self.points, &self.widths, self.width, samples.len());
        let reach = widths.iter().fold(self.width, |a, &b| a.max(b)) * 0.5 + self.falloff;
        let low = samples.iter().fold(Vec2::MAX, |a, p| a.min(p.xz())) - Vec2::splat(reach);
        let high = samples.iter().fold(Vec2::MIN, |a, p| a.max(p.xz())) + Vec2::splat(reach);
        Arc::new((0..COUNT).map(|i| {
            let at = origin - Vec2::splat(256.0) + Vec2::new((i % SIDE) as f32, (i / SIDE) as f32) * 2.0;
            if at.cmplt(low).any() || at.cmpgt(high).any() { return [0.0; 2]; }
            terrain_tools::nearest_width(&samples, &widths, at).map_or([0.0; 2], |(distance, height, width)|
                [terrain_tools::path_weight(distance, width, self.falloff), height + self.offset])
        }).collect())
    }
}

#[derive(Clone)]
pub enum Kind {
    Sculpt(Arc<Vec<f32>>),
    Path { shape: PathShape, raster: Arc<Vec<[f32; 2]>> },
    Generator { shape: Arc<GeneratorShape>, offsets: Arc<Vec<f32>> },
}

/// A generator that stays adjustable. Tiles that share it hold the same `id`.
#[derive(Clone)]
pub struct GeneratorShape {
    pub id: u64,
    pub settings: OpSettings,
    pub feather: f32,
    /// The selected ground, as 2 m points in world space.
    pub area: Arc<Vec<Key>>,
}

impl GeneratorShape {
    /// The rise per vertex of the tile at `origin`.
    fn raster(&self, origin: Vec2) -> Arc<Vec<f32>> {
        let selection = self.area.iter().copied().collect();
        let weights = area_ops::weights(&selection, self.feather);
        // These operations add to the ground, so they can run on a flat one.
        let flat: Heights = self.area.iter().map(|&k| (k, 0.0)).collect();
        let rise = area_ops::apply(&self.settings, &weights, &flat);
        Arc::new((0..COUNT).map(|i| {
            let at = origin - Vec2::splat(256.0) + Vec2::new((i % SIDE) as f32, (i / SIDE) as f32) * 2.0;
            rise.get(&area_ops::key(at)).copied().unwrap_or(0.0)
        }).collect())
    }
}

/// How a sculpt layer acts on what lies below it.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Blend {
    #[default]
    Add,
    RaiseOnly,
    LowerOnly,
}

impl Blend {
    fn of(self, offset: f32) -> f32 {
        match self {
            Blend::Add => offset,
            Blend::RaiseOnly => offset.max(0.0),
            Blend::LowerOnly => offset.min(0.0),
        }
    }
}

fn layer_name(count: usize) -> String { format!("Layer {}", count + 1) }

#[derive(Clone)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub kind: Kind,
    pub locked: bool,
    pub blend: Blend,
    /// Share of the layer per vertex; `None` is everywhere.
    pub mask: Option<Arc<Vec<f32>>>,
    /// Id of the zone layer this is a part of, 0 for a layer of this tile alone.
    /// Zone layers are sculpt layers and lie above all others.
    pub zone: u64,
}

impl Layer {
    /// A sculpt layer that changes nothing.
    pub fn is_flat(&self) -> bool {
        matches!(&self.kind, Kind::Sculpt(offsets) if offsets.iter().all(|&o| o == 0.0))
    }

    fn weight(&self, i: usize) -> f32 {
        self.opacity * self.mask.as_ref().map_or(1.0, |m| m[i])
    }
}

/// The data is shared between undo steps and copied only where it changes.
#[derive(Clone, Default)]
pub struct LayerStack {
    base: Arc<Vec<f32>>,
    /// Bottom first.
    pub layers: Vec<Layer>,
    /// 0 is the base, i + 1 is `layers[i]`.
    pub active: usize,
}

impl LayerStack {
    /// Whether only brush strokes lie between the two: no layer was added,
    /// removed or set differently.
    pub fn same_setup(&self, other: &Self) -> bool {
        self.layers.len() == other.layers.len() && self.layers.iter().zip(&other.layers).all(|(a, b)|
            a.zone == b.zone && a.visible == b.visible && a.opacity == b.opacity && a.blend == b.blend
                && match (&a.mask, &b.mask) {
                    (None, None) => true,
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    _ => false,
                }
                && match (&a.kind, &b.kind) {
                    (Kind::Sculpt(_), Kind::Sculpt(_)) => true,
                    (Kind::Path { raster: a, .. }, Kind::Path { raster: b, .. }) => Arc::ptr_eq(a, b),
                    (Kind::Generator { offsets: a, .. }, Kind::Generator { offsets: b, .. }) => Arc::ptr_eq(a, b),
                    _ => false,
                })
    }

    /// Without layers the brushes work on the heights directly.
    pub fn is_empty(&self) -> bool { self.layers.is_empty() }

    fn begin(&mut self, heights: &[f32]) {
        if self.layers.is_empty() {
            self.base = Arc::new(heights.to_vec());
            self.active = 0;
        }
    }

    fn push(&mut self, name: String, kind: Kind) {
        let at = self.own_count();
        self.layers.insert(at, Layer { name, visible: true, opacity: 1.0, kind, locked: false,
            blend: Blend::Add, mask: None, zone: 0 });
        self.active = at + 1;
    }

    /// How many layers belong to this tile alone. Those of the zone follow.
    pub fn own_count(&self) -> usize {
        self.layers.iter().position(|l| l.zone != 0).unwrap_or(self.layers.len())
    }

    /// Brush into this tile's part of a zone layer, which is made if it is missing.
    pub fn choose_zone(&mut self, layer: &crate::zone_layers::ZoneLayer, heights: &[f32]) {
        let index = match self.layers.iter().position(|l| l.zone == layer.id) {
            Some(index) => index,
            None => {
                self.begin(heights);
                self.layers.push(Layer { name: String::new(), visible: layer.visible, opacity: layer.opacity,
                    kind: Kind::Sculpt(Arc::new(vec![0.0; COUNT])), locked: false, blend: layer.blend, mask: None,
                    zone: layer.id });
                self.layers.len() - 1
            }
        };
        self.layers[index].name.clone_from(&layer.name);
        self.layers[index].locked = layer.locked;
        self.active = index + 1;
    }

    /// Drop a zone layer but keep its shape in what lies below the zone layers.
    pub fn bake(&mut self, index: usize) {
        let Some(layer) = self.layers.get(index).filter(|l| l.zone != 0) else { return };
        if !layer.visible { return self.remove(index); }
        let Kind::Sculpt(offsets) = &layer.kind else { return };
        let rise: Vec<f32> = (0..COUNT).map(|i| layer.blend.of(offsets[i]) * layer.weight(i)).collect();
        self.remove(index);
        let own = self.own_count();
        if own == 0 {
            for (base, add) in Arc::make_mut(&mut self.base).iter_mut().zip(&rise) { *base += add; }
            return;
        }
        if !self.takes_in(own - 1) {
            let active = self.active;
            self.push(layer_name(own), Kind::Sculpt(Arc::new(rise)));
            self.active = if active > own { active + 1 } else { active };
            return;
        }
        let below = &mut self.layers[own - 1];
        let opacity = below.opacity;
        if let Kind::Sculpt(offsets) = &mut below.kind {
            for (offset, add) in Arc::make_mut(offsets).iter_mut().zip(&rise) { *offset += add / opacity; }
        }
    }

    /// Put the layers of this tile into its ground; those of the zone stay.
    pub fn flatten_own(&mut self) {
        let own = self.own_count();
        self.base = Arc::new((0..COUNT).map(|i| self.height_of(own, i)).collect());
        self.layers.drain(..own);
        self.active = self.active.saturating_sub(own);
    }

    pub fn add_generator(&mut self, heights: &[f32], shape: GeneratorShape, origin: Vec2) {
        self.begin(heights);
        let name = crate::area_ops::GENERATORS.iter().chain(crate::area_ops::FILTERS.iter())
            .find(|g| g.0 == shape.settings.op).map_or("Generator", |g| g.1);
        let name = format!("{name} {}", self.layers.len() + 1);
        let offsets = shape.raster(origin);
        self.push(name, Kind::Generator { shape: Arc::new(shape), offsets });
    }

    pub fn active_generator(&self) -> Option<&GeneratorShape> {
        match &self.layers.get(self.active.checked_sub(1)?)?.kind {
            Kind::Generator { shape, .. } => Some(shape),
            _ => None,
        }
    }

    pub fn has_generator(&self, id: u64) -> bool {
        self.layers.iter().any(|l| matches!(&l.kind, Kind::Generator { shape, .. } if shape.id == id))
    }

    /// New settings for every layer of one generator.
    pub fn set_generator(&mut self, id: u64, settings: OpSettings, origin: Vec2) {
        for layer in &mut self.layers {
            let Kind::Generator { shape, offsets } = &mut layer.kind else { continue };
            if shape.id != id { continue; }
            Arc::make_mut(shape).settings = settings;
            *offsets = shape.raster(origin);
        }
    }

    pub fn remove_generator(&mut self, id: u64) {
        while let Some(index) = self.layers.iter()
            .position(|l| matches!(&l.kind, Kind::Generator { shape, .. } if shape.id == id)) {
            self.remove(index);
        }
    }

    pub fn duplicate(&mut self, index: usize) {
        let Some(layer) = self.layers.get(index).filter(|l| l.zone == 0) else { return };
        let mut copy = layer.clone();
        copy.name = format!("{} copy", copy.name);
        copy.locked = false;
        self.layers.insert(index + 1, copy);
        self.active = index + 2;
    }

    pub fn add_sculpt(&mut self, heights: &[f32]) {
        self.begin(heights);
        let name = layer_name(self.own_count());
        self.push(name, Kind::Sculpt(Arc::new(vec![0.0; COUNT])));
    }

    pub fn add_path(&mut self, heights: &[f32], shape: PathShape, origin: Vec2) {
        self.begin(heights);
        let name = format!("Path {}", self.layers.len() + 1);
        let raster = shape.raster(origin);
        self.push(name, Kind::Path { shape, raster });
    }

    /// New points or settings for the active path layer.
    pub fn set_path(&mut self, shape: PathShape, origin: Vec2) -> bool {
        let Some(layer) = self.active.checked_sub(1).and_then(|i| self.layers.get_mut(i)) else { return false };
        let Kind::Path { shape: old, raster } = &mut layer.kind else { return false };
        *raster = shape.raster(origin);
        *old = shape;
        true
    }

    pub fn active_path(&self) -> Option<&PathShape> {
        match &self.layers.get(self.active.checked_sub(1)?)?.kind {
            Kind::Path { shape, .. } => Some(shape),
            _ => None,
        }
    }

    pub fn remove(&mut self, index: usize) {
        if index >= self.layers.len() { return; }
        self.layers.remove(index);
        if self.active > index { self.active -= 1; }
    }

    /// Swap with the neighbour above (`up`) or below.
    pub fn shift(&mut self, index: usize, up: bool) {
        let other = if up { index + 1 } else { index.wrapping_sub(1) };
        let own = self.own_count();
        if index >= own || other >= own { return; }
        self.layers.swap(index, other);
        if self.active == index + 1 { self.active = other + 1; }
        else if self.active == other + 1 { self.active = index + 1; }
    }

    /// The layer below can take another one in: it is the base or a sculpt layer.
    pub fn can_merge(&self, index: usize) -> bool {
        index < self.layers.len() && self.layers[index].visible && !self.layers[index].locked && self.layers[index].zone == 0
            && (index == 0 || self.takes_in(index - 1))
    }

    /// Whether the shape of another layer can be added to this one.
    fn takes_in(&self, index: usize) -> bool {
        let below = &self.layers[index];
        matches!(below.kind, Kind::Sculpt(_)) && below.visible && below.opacity >= 0.05
            && !below.locked && below.blend == Blend::Add && below.mask.is_none()
    }

    pub fn merge_down(&mut self, index: usize) {
        if !self.can_merge(index) { return; }
        let change: Vec<f32> = (0..COUNT).map(|i| self.height_of(index + 1, i) - self.height_of(index, i)).collect();
        if index == 0 {
            for (base, add) in Arc::make_mut(&mut self.base).iter_mut().zip(&change) { *base += add; }
        } else {
            let below = &mut self.layers[index - 1];
            if let Kind::Sculpt(offsets) = &mut below.kind {
                for (offset, add) in Arc::make_mut(offsets).iter_mut().zip(&change) {
                    *offset += add / below.opacity;
                }
            }
        }
        self.remove(index);
        self.active = index;
    }

    /// Height of vertex `i` with the lowest `count` layers applied.
    fn height_of(&self, count: usize, i: usize) -> f32 {
        let mut height = self.base[i];
        for layer in self.layers[..count].iter().filter(|l| l.visible) {
            match &layer.kind {
                Kind::Sculpt(offsets) | Kind::Generator { offsets, .. } => {
                    height += layer.blend.of(offsets[i]) * layer.weight(i);
                }
                Kind::Path { raster, .. } => {
                    let [weight, target] = raster[i];
                    height += (target - height) * weight * layer.weight(i);
                }
            }
        }
        height
    }

    pub fn height(&self, i: usize) -> f32 {
        quantize(self.height_of(self.layers.len(), i))
    }

    /// Why the active layer takes no brush strokes, if it does not.
    pub fn blocked(&self) -> Option<&'static str> {
        let layer = &self.layers.get(self.active.checked_sub(1)?)?;
        if layer.locked {
            Some("The chosen layer is locked.")
        } else if matches!(layer.kind, Kind::Generator { .. }) {
            Some("A generator layer is chosen: pick Base or a sculpt layer to brush.")
        } else if matches!(layer.kind, Kind::Path { .. }) {
            Some("A path layer is chosen: pick Base or a sculpt layer to brush.")
        } else if !layer.visible || layer.opacity < 0.05 {
            Some("The chosen layer is hidden.")
        } else {
            None
        }
    }

    /// Record a brush change of the result (`from` to `to` at vertex `i`) in the
    /// active layer and return the height the stack now gives there.
    pub fn absorb(&mut self, i: usize, from: f32, to: f32) -> f32 {
        if self.blocked().is_some() { return from; }
        // Path layers above pull the vertex back; where they own it, nothing is recorded.
        let response: f32 = self.layers[self.active..].iter().filter(|l| l.visible)
            .filter_map(|l| match &l.kind {
                Kind::Path { raster, .. } => Some(1.0 - raster[i][0] * l.weight(i)),
                _ => None,
            }).product();
        if response < 0.05 { return from; }
        match self.active.checked_sub(1) {
            None => Arc::make_mut(&mut self.base)[i] += to - from,
            Some(index) => {
                let layer = &mut self.layers[index];
                let weight = layer.weight(i);
                if weight < 0.05 { return from; }
                if let Kind::Sculpt(offsets) = &mut layer.kind {
                    Arc::make_mut(offsets)[i] += (to - from) / weight;
                }
            }
        }
        self.height(i)
    }

    /// Match the stack to the heights of the file. Rounding, a repaired seam or a
    /// lifted tile go into the base; returns false when the file is another terrain.
    pub fn adopt(&mut self, heights: &[f32], present: &[bool]) -> bool {
        let difference: Vec<f32> = (0..COUNT)
            .map(|i| if present[i] { heights[i] - self.height(i) } else { 0.0 }).collect();
        let mut sorted: Vec<f32> = (0..COUNT).filter(|&i| present[i]).map(|i| difference[i]).collect();
        if sorted.is_empty() { return false; }
        sorted.sort_by(f32::total_cmp);
        let shift = sorted[sorted.len() / 2];
        let close = sorted.iter().filter(|&&d| (d - shift).abs() <= 0.25).count();
        if close * 50 < sorted.len() * 49 { return false; }
        for (base, difference) in Arc::make_mut(&mut self.base).iter_mut().zip(difference) {
            *base += difference;
        }
        true
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend(3u32.to_le_bytes());
        let floats = |out: &mut Vec<u8>, values: &[f32]| values.iter().for_each(|v| out.extend(v.to_le_bytes()));
        floats(&mut out, &self.base);
        out.extend((self.layers.len() as u32).to_le_bytes());
        out.extend((self.active as u32).to_le_bytes());
        for layer in &self.layers {
            out.extend((layer.name.len() as u32).to_le_bytes());
            out.extend(layer.name.as_bytes());
            out.push(layer.visible as u8);
            floats(&mut out, &[layer.opacity]);
            out.push(layer.locked as u8);
            out.push(layer.blend as u8);
            out.extend(layer.zone.to_le_bytes());
            out.push(layer.mask.is_some() as u8);
            if let Some(mask) = &layer.mask { floats(&mut out, mask); }
            match &layer.kind {
                Kind::Sculpt(offsets) => {
                    out.push(0);
                    floats(&mut out, offsets);
                }
                Kind::Path { shape, .. } => {
                    out.push(1);
                    floats(&mut out, &[shape.width, shape.falloff, shape.offset]);
                    out.extend((shape.points.len() as u32).to_le_bytes());
                    for point in &shape.points { floats(&mut out, &point.to_array()); }
                    let widths: Vec<f32> = (0..shape.points.len())
                        .map(|i| shape.widths.get(i).copied().unwrap_or(0.0)).collect();
                    floats(&mut out, &widths);
                }
                Kind::Generator { shape, .. } => {
                    out.push(2);
                    let s = &shape.settings;
                    out.extend(shape.id.to_le_bytes());
                    out.push(s.op as u8);
                    floats(&mut out, &[s.height, s.size, s.amount, s.talus, s.angle, shape.feather]);
                    out.extend(s.passes.to_le_bytes());
                    out.extend(s.seed.to_le_bytes());
                    out.extend((shape.area.len() as u32).to_le_bytes());
                    for &(x, z) in shape.area.iter() {
                        out.extend(x.to_le_bytes());
                        out.extend(z.to_le_bytes());
                    }
                }
            }
        }
        out
    }

    pub fn from_bytes(bytes: &[u8], origin: Vec2) -> Option<Self> {
        let mut at = 0usize;
        let mut take = |n: usize| {
            let part = bytes.get(at..at.checked_add(n)?)?;
            at += n;
            Some(part)
        };
        macro_rules! number {
            () => { u32::from_le_bytes(take(4)?.try_into().ok()?) as usize };
        }
        macro_rules! floats {
            ($n:expr) => {
                take($n * 4)?.chunks_exact(4)
                    .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect::<Vec<f32>>()
            };
        }
        if take(4)? != MAGIC { return None; }
        let version = number!();
        if !(1..=3).contains(&version) { return None; }
        let base = Arc::new(floats!(COUNT));
        let (count, active) = (number!(), number!());
        if count > 256 || active > count { return None; }
        let mut layers = Vec::with_capacity(count);
        for _ in 0..count {
            let length = number!();
            let name = String::from_utf8(take(length)?.to_vec()).ok()?;
            let visible = take(1)?[0] != 0;
            let opacity = floats!(1)[0];
            let (mut locked, mut blend, mut mask, mut zone) = (false, Blend::Add, None, 0);
            if version >= 2 {
                locked = take(1)?[0] != 0;
                blend = *[Blend::Add, Blend::RaiseOnly, Blend::LowerOnly].get(take(1)?[0] as usize)?;
                if version >= 3 { zone = u64::from_le_bytes(take(8)?.try_into().ok()?); }
                if take(1)?[0] != 0 { mask = Some(Arc::new(floats!(COUNT))); }
            }
            let kind = match take(1)?[0] {
                0 => Kind::Sculpt(Arc::new(floats!(COUNT))),
                1 => {
                    let settings = floats!(3);
                    let points = number!();
                    if points > 4096 { return None; }
                    let count = points;
                    let points = floats!(points * 3).chunks_exact(3).map(Vec3::from_slice).collect();
                    let widths = if version >= 2 { floats!(count) } else { Vec::new() };
                    let shape = PathShape { points, widths, width: settings[0], falloff: settings[1], offset: settings[2] };
                    let raster = shape.raster(origin);
                    Kind::Path { shape, raster }
                }
                2 => {
                    let id = u64::from_le_bytes(take(8)?.try_into().ok()?);
                    let op = take(1)?[0] as usize;
                    let f = floats!(6);
                    let (passes, seed, count) = (number!() as u32, number!() as u32, number!());
                    if count > 1 << 22 { return None; }
                    let area = take(count * 8)?.chunks_exact(8).map(|c| (
                        i32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                        i32::from_le_bytes([c[4], c[5], c[6], c[7]]))).collect();
                    let settings = OpSettings { op: *Op::ALL.get(op)?, height: f[0], size: f[1], amount: f[2],
                        talus: f[3], angle: f[4], passes, seed };
                    let shape = GeneratorShape { id, settings, feather: f[5], area: Arc::new(area) };
                    let offsets = shape.raster(origin);
                    Kind::Generator { shape: Arc::new(shape), offsets }
                }
                _ => return None,
            };
            layers.push(Layer { name, visible, opacity, kind, locked, blend, mask, zone });
        }
        Some(Self { base, layers, active })
    }
}

/// Native heights are u16 with 1/8 meter resolution.
pub fn quantize(height: f32) -> f32 {
    (((height + 2048.0) * 8.0).round().clamp(0.0, 65535.0)) / 8.0 - 2048.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn road() -> PathShape {
        PathShape { points: vec![Vec3::new(-100.0, 2.0, 0.0), Vec3::new(100.0, 2.0, 0.0)], widths: Vec::new(),
            width: 8.0, falloff: 4.0, offset: 0.0 }
    }

    #[test]
    fn a_road_can_be_moved_and_removed_without_losing_the_hill() {
        let flat = vec![0.0; COUNT];
        let middle = 128 * SIDE + 128; // world (0, 0)
        let mut stack = LayerStack::default();
        stack.add_sculpt(&flat);
        assert_eq!(stack.absorb(middle, 0.0, 30.0), 30.0);
        stack.add_path(&flat, road(), Vec2::ZERO);
        assert_eq!(stack.height(middle), 2.0);
        assert!(stack.blocked().is_some());
        // Brushing under the road records nothing.
        stack.active = 1;
        assert_eq!(stack.absorb(middle, 2.0, 9.0), 2.0);
        stack.active = 2;
        let mut moved = road();
        moved.points.iter_mut().for_each(|p| p.z = 100.0);
        assert!(stack.set_path(moved, Vec2::ZERO));
        assert_eq!(stack.height(middle), 30.0);
        stack.remove(1);
        assert_eq!(stack.height(178 * SIDE + 128), 0.0);
        assert_eq!(stack.height(middle), 30.0);
    }

    #[test]
    fn hide_fade_merge_and_save_give_the_same_ground() {
        let mut stack = LayerStack::default();
        stack.add_sculpt(&vec![1.0; COUNT]);
        let at = 128 * SIDE + 128;
        stack.absorb(at, 1.0, 9.0);
        stack.layers[0].opacity = 0.5;
        assert_eq!(stack.height(at), 5.0);
        stack.layers[0].visible = false;
        assert_eq!(stack.height(at), 1.0);
        stack.layers[0].visible = true;
        stack.add_path(&[], road(), Vec2::ZERO);
        let before: Vec<f32> = (0..COUNT).map(|i| stack.height(i)).collect();

        let loaded = LayerStack::from_bytes(&stack.to_bytes(), Vec2::ZERO).unwrap();
        assert!((0..COUNT).all(|i| loaded.height(i) == before[i]));
        assert_eq!(loaded.layers.len(), 2);
        assert!(LayerStack::from_bytes(&stack.to_bytes()[..100], Vec2::ZERO).is_none());

        assert!(stack.can_merge(1));
        stack.merge_down(1);
        stack.merge_down(0);
        assert!(stack.is_empty());
        assert!((0..COUNT).all(|i| (stack.height(i) - before[i]).abs() <= 0.125));
    }

    #[test]
    fn lock_blend_mask_and_generator_layers_work_and_survive_saving() {
        let flat = vec![0.0; COUNT];
        let at = 128 * SIDE + 128; // world (0, 0)
        let mut stack = LayerStack::default();
        stack.add_sculpt(&flat);
        stack.absorb(at, 0.0, -6.0);
        stack.layers[0].blend = Blend::RaiseOnly;
        assert_eq!(stack.height(at), 0.0);
        stack.layers[0].blend = Blend::Add;
        stack.layers[0].mask = Some(Arc::new(vec![0.5; COUNT]));
        assert_eq!(stack.height(at), -3.0);
        stack.layers[0].locked = true;
        assert!(stack.blocked().is_some());
        stack.duplicate(0);
        assert_eq!(stack.height(at), -6.0);

        let area = area_ops::rectangle(Vec2::splat(-40.0), Vec2::splat(40.0));
        let settings = OpSettings { op: Op::Raise, height: 10.0, ..Default::default() };
        let shape = GeneratorShape { id: 7, settings, feather: 0.0, area: Arc::new(area) };
        stack.add_generator(&flat, shape, Vec2::ZERO);
        assert_eq!(stack.height(at), 4.0);
        stack.set_generator(7, OpSettings { height: 20.0, ..settings }, Vec2::ZERO);
        assert_eq!(stack.height(at), 14.0);
        let loaded = LayerStack::from_bytes(&stack.to_bytes(), Vec2::ZERO).unwrap();
        assert!((0..COUNT).all(|i| loaded.height(i) == stack.height(i)));
        assert!(loaded.layers[0].locked && loaded.has_generator(7));
        stack.remove_generator(7);
        assert_eq!(stack.height(at), -6.0);
    }

    #[test]
    fn a_lifted_tile_is_adopted_and_a_foreign_one_is_not() {
        let present = vec![true; COUNT];
        let mut stack = LayerStack::default();
        stack.add_sculpt(&vec![0.0; COUNT]);
        stack.absorb(0, 0.0, 4.0);
        let lifted: Vec<f32> = (0..COUNT).map(|i| stack.height(i) + 50.0).collect();
        assert!(stack.adopt(&lifted, &present));
        assert_eq!((stack.height(0), stack.height(1)), (54.0, 50.0));
        let other: Vec<f32> = (0..COUNT).map(|i| (i % 97) as f32).collect();
        assert!(!stack.adopt(&other, &present));
    }
}
