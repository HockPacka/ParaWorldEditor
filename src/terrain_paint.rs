//! Native WildStar AREA terrain splat and RGB editor with guarded native Save As.
//! Block 19/20 weight encoding and multi-AREA boundary writes remain unavailable.
use crate::texture_size;
use bevy::prelude::*;
use bevy_egui::egui;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use wildstar_formats::area::RawArea;
use wildstar_formats::tbl::WorldLayer;
use wildstar_formats::tex::decode_tex;
use crate::{client_data::ClientFiles, terrain_material,
    terrain_splat::{CELLS_PER_SIDE, CELL_TEXEL_INTERVALS, SPLAT_CELL_SAMPLES, SPLAT_MAP_SIDE}};

pub const MAP_SIDE: usize = CELLS_PER_SIDE * CELL_SIDE;
const CELL_SIDE: usize = CELL_TEXEL_INTERVALS;
const MAX_UNDO: usize = 32;
/// Peak weight (of 255) below which a layer counts as not visible in a cell (BC1 noise).
const UNUSED_WEIGHT: u8 = 8;
/// Width of the fade towards a full cell, in paint texels of 0.5 m.
const FEATHER_TEXELS: f32 = 8.0;
const PAGE: usize = 12;
const SAMPLES_ON_EDGE: usize = CELL_SIDE + SPLAT_CELL_SAMPLES;
pub const SPLAT_BYTES: usize = SPLAT_MAP_SIDE * SPLAT_MAP_SIDE * 4;

fn pixel_offset(cell: usize, x: usize, z: usize, cell_side: usize) -> usize {
    let cx = cell % CELLS_PER_SIDE * cell_side;
    let cz = cell / CELLS_PER_SIDE * cell_side;
    ((cz + z) * (CELLS_PER_SIDE * cell_side) + cx + x) * 4
}

/// The painted weights of a sample in a render overlay, if it was painted.
pub(crate) fn overlay_weights(overlay: &[u8], cell: usize, x: usize, z: usize) -> Option<[f32; 4]> {
    let at = pixel_offset(cell, x, z, SPLAT_CELL_SAMPLES);
    let texel = overlay.get(at..at + 4)?;
    let sum: u32 = texel.iter().map(|&v| u32::from(v)).sum();
    (sum > 0).then(|| std::array::from_fn(|k| f32::from(texel[k]) / sum as f32))
}

fn border_samples() -> impl Iterator<Item = (usize, usize)> {
    (0..CELL_SIDE).map(|z| (CELL_SIDE, z))
        .chain((0..SPLAT_CELL_SAMPLES).map(|x| (x, CELL_SIDE)))
}

fn copy_interiors(interior: &mut [u8], atlas: &[u8]) {
    for cell in 0..CELLS_PER_SIDE * CELLS_PER_SIDE {
        for z in 0..CELL_SIDE {
            let src = pixel_offset(cell, 0, z, SPLAT_CELL_SAMPLES);
            let dst = pixel_offset(cell, 0, z, CELL_SIDE);
            interior[dst..dst + CELL_SIDE * 4].copy_from_slice(&atlas[src..src + CELL_SIDE * 4]);
        }
    }
}

fn read_splat_pixels(pixels: &[u8]) -> Option<(Vec<u8>, Vec<[u8; 4]>)> {
    if pixels.len() == MAP_SIDE * MAP_SIDE * 4 {
        return Some((pixels.to_vec(), Vec::new()));
    }
    if pixels.len() != SPLAT_BYTES {
        return None;
    }
    let mut interior = vec![0; MAP_SIDE * MAP_SIDE * 4];
    copy_interiors(&mut interior, pixels);
    let mut edges = Vec::with_capacity(CELLS_PER_SIDE * CELLS_PER_SIDE * SAMPLES_ON_EDGE);
    for cell in 0..CELLS_PER_SIDE * CELLS_PER_SIDE {
        for (x, z) in border_samples() {
            let at = pixel_offset(cell, x, z, SPLAT_CELL_SAMPLES);
            edges.push(pixels[at..at + 4].try_into().unwrap());
        }
    }
    Some((interior, edges))
}

fn upload_interiors(interior: &[u8], atlas: &mut [u8]) {
    for cell in 0..CELLS_PER_SIDE * CELLS_PER_SIDE {
        for z in 0..CELL_SIDE {
            let src = pixel_offset(cell, 0, z, CELL_SIDE);
            let dst = pixel_offset(cell, 0, z, SPLAT_CELL_SAMPLES);
            atlas[dst..dst + CELL_SIDE * 4].copy_from_slice(&interior[src..src + CELL_SIDE * 4]);
        }
    }
}

/// A trailing sample is owned by the leading row/column of its neighbour
/// when that neighbour is edited. Outside this tile retain the authored edge.
fn border_owner(cell: usize, x: usize, z: usize) -> Option<(usize, usize)> {
    let cx = cell % CELLS_PER_SIDE + x / CELL_SIDE;
    let cz = cell / CELLS_PER_SIDE + z / CELL_SIDE;
    if cx >= CELLS_PER_SIDE || cz >= CELLS_PER_SIDE {
        return None;
    }
    let owner = cz * CELLS_PER_SIDE + cx;
    Some((owner, pixel_offset(owner, x % CELL_SIDE, z % CELL_SIDE, CELL_SIDE)))
}

fn remap_weights(weights: &[u8], from: [u32; 4], to: [u32; 4]) -> Option<[u8; 4]> {
    wildstar_formats::area::texture_write::seam_weights(weights.try_into().ok()?, from, to)
}

fn write_paint_weight(dst: &mut [u8], weights: [u8; 4]) {
    let total: u16 = weights.iter().map(|&weight| u16::from(weight)).sum();
    match total {
        0 | 255 => dst.copy_from_slice(&weights),
        _ => {
            let mut scaled = weights.map(|weight| (u16::from(weight) * 255 / total) as u8);
            let remainder = 255 - scaled.iter().copied().sum::<u8>();
            let strongest = (0..4).max_by_key(|&slot| weights[slot]).unwrap();
            scaled[strongest] += remainder;
            dst.copy_from_slice(&scaled);
        }
    }
}

#[derive(Clone,Copy,PartialEq,Eq,Default)]
pub enum PaintMode { #[default] Paint, Erase, Smooth }

#[derive(Clone,Copy,PartialEq,Eq,Default)]
pub enum ColorMode {
    #[default]
    Color,
    Darken,
    Lighten,
    Smooth,
    /// Not in the list: held Ctrl takes the paint away again (back to the colour the tile was loaded with).
    Erase,
    Overlay,
    Saturate,
    Desaturate,
    /// Not a colour: the painted texture size.
    Size(texture_size::Brush),
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    weights: Vec<u8>,
    slots: Vec<[u32;4]>,
    colors: Vec<u8>,
}
#[derive(Resource,Default)]
pub struct TerrainPaint {
    /// Where the last export could not reproduce the painting exactly.
    pub export_warnings: Vec<String>,
    full_cells: std::collections::BTreeSet<usize>,
    /// Preview-only texture size factor per WorldLayer ID (1 = as in WorldLayer.tbl).
    pub layer_scale: std::collections::BTreeMap<u32, f32>,
    pub origin: Vec2,
    pub weights: Vec<u8>,
    baseline: Vec<u8>,
    weight_edges: Vec<[u8; 4]>,
    weight_overlay: Option<Arc<Vec<u8>>>,
    pub slots: Vec<[u32;4]>,
    baseline_slots: Vec<[u32;4]>,
    pub colors: Vec<u8>,
    baseline_colors: Vec<u8>,
    color_edges: Vec<[u8; 4]>,
    /// Source-specific, read-only visual rasters. Neither affects native AREA exports.
    rgb_bit3: Vec<u8>,
    rgb_bit13: Vec<u8>,
    alpha_bit13: Vec<u8>,
    color_present: Vec<bool>,
    pub color: [u8;3],
    pub color_mode: ColorMode,
    present: Vec<bool>,
    stroke: Option<Snapshot>,
    undo: Vec<Snapshot>,
    /// Undo steps filed so far, for the shared history.
    pub pushes: u64,
    /// Where the running stroke may act, see `shaping::Masks`.
    pub mask: Option<Arc<Vec<f32>>>,
    redo: Vec<Snapshot>,
    pub revision: u64,
    pub gpu_revision: u64,
    pub weights_revision: u64,
    pub colors_revision: u64,
    pub gpu_weights_revision: u64,
    pub gpu_colors_revision: u64,
    /// The cells have other textures than the tile draws.
    pub rebuild_pending: bool,
    /// The map's own materials were edited.
    pub reload_materials: bool,
    pub selected_id: Option<u32>,
    /// The texture "Replace" takes away.
    pub replace_from: Option<u32>,
    /// The texture that takes its place.
    pub replace_to: Option<u32>,
    /// The swap acts on the selected cell only, not the whole tile.
    pub swap_cell_only: bool,
    pub bulk_message: String,
    /// Mark the cells that already show 4 textures.
    pub show_full: bool,
    pub mode: PaintMode,
    /// Optional maximum layer weight in percent for additive painting.
    pub coverage_limit: Option<u8>,
    pub query: String,
    pub page: usize,
    pub error: String,
    library_root: String,
    pub library: Vec<WorldLayer>,
    previews: HashMap<u32, egui::TextureHandle>,
    /// The interface pass that last read a preview image.
    preview_pass: u64,
}
impl TerrainPaint {
    pub fn reset(&mut self) {
        let layer_scale = std::mem::take(&mut self.layer_scale);
        *self = Self { layer_scale, pushes: self.pushes, ..Self::default() };
    }
    pub fn ready(&self) -> bool {
        self.weights.len() == MAP_SIDE*MAP_SIDE*4 && self.slots.len()==256
    }
    /// The game stores the repeat length with the WorldLayer, so another size of
    /// a texture is another layer. Offers those of the chosen one.
    pub fn size_picker(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.selected_id else { return };
        let sizes = sizes_of(&self.library, id);
        let Some(current) = self.library.iter().find(|l| l.id == id).map(|l| l.meters_per_tile) else { return };
        ui.label(egui::RichText::new(format!("Texture size of #{id}: repeats every {current:.0} m")).strong());
        if sizes.len() < 2 {
            ui.small("The game has this texture in this size only.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for (metres, layer) in sizes {
                if ui.selectable_label(metres == current, format!("{metres:.0} m"))
                    .on_hover_text(format!("WorldLayer #{layer}")).clicked() && metres != current {
                    self.selected_id = Some(layer);
                }
            }
        });
        ui.small("Paint with it, or \"Assign\" it to a slot to resize what is there.");
    }
    pub fn load(&mut self, area: &RawArea, pixels: &[u8], origin: Vec2) -> Result<(),String> {
        let (interior, edges) = read_splat_pixels(pixels)
            .ok_or("Terrain splat has an invalid RGBA8 size")?;
        let library_root = std::mem::take(&mut self.library_root);
        let library = std::mem::take(&mut self.library);
        let previews = std::mem::take(&mut self.previews);
        let layer_scale = std::mem::take(&mut self.layer_scale);
        self.reset();
        self.layer_scale = layer_scale;
        self.library_root = library_root;
        self.library = library;
        self.previews = previews;
        self.origin=origin;
        self.baseline = interior.clone();
        self.weights = interior;
        self.weight_edges = edges;
        self.present=area.cells.iter().map(|c|c.as_ref().and_then(|c|c.block(1)).is_some()).collect();
        self.slots=area.cells.iter().map(|c|c.as_ref().and_then(|c|c.layers()).unwrap_or([0;4])).collect();
        self.baseline_slots=self.slots.clone();
        self.color_present=area.cells.iter().map(|c|c.as_ref()
            .is_some_and(|c|c.block(3).is_some()||c.block(13).is_some())).collect();
        self.color=[128,128,128];
        // Any slot can be the empty one, also the first.
        self.selected_id=self.slots.iter().zip(&self.present)
            .filter(|(_,p)|**p).flat_map(|(slots,_)|slots.iter().copied()).find(|&id|id!=0);
        Ok(())
    }
    pub fn load_colors(&mut self,pixels:&[u8],area:&RawArea)->Result<(),String>{
        if !self.ready() {
            return Err("Terrain weights must be loaded before tint".into());
        }
        let (interior, edges) = read_splat_pixels(pixels)
            .ok_or("Terrain tint has an invalid RGBA8 size")?;
        self.baseline_colors = interior.clone();
        self.colors = interior;
        self.color_edges = edges;
        self.rgb_bit3=vec![128;MAP_SIDE*MAP_SIDE*3];
        self.rgb_bit13=vec![128;MAP_SIDE*MAP_SIDE*3];
        self.alpha_bit13=vec![0;MAP_SIDE*MAP_SIDE];
        let rgb565=|n:u16|{
            let r=((n>>11)&31) as u8;
            let g=((n>>5)&63) as u8;
            let b=(n&31) as u8;
            [(r<<3)|(r>>2),(g<<2)|(g>>4),(b<<3)|(b>>2)]
        };
        for (cell_idx,cell) in area.cells.iter().enumerate(){
            let Some(cell)=cell.as_ref() else{continue;};
            let cx=cell_idx%16*64;
            let cz=cell_idx/16*64;
            // Decode each source block once. The former per-texel path looked up
            // the same block and decompressed the same BC2 endpoints 16 times.
            if let Some(raw)=cell.block(3){
                for z in 0..64{
                    for x in 0..64{
                        let source=(z*65+x)*2;
                        let Some(bytes)=raw.get(source..source+2) else{continue;};
                        let n=u16::from_le_bytes(bytes.try_into().unwrap());
                        let px=(cz+z)*MAP_SIDE+cx+x;
                        self.rgb_bit3[px*3..px*3+3].copy_from_slice(&rgb565(n));
                    }
                }
            }
            let Some(raw)=cell.block(13).filter(|b|b.len()>=4624) else{continue;};
            for bz in 0..17{
                for bx in 0..17{
                    let block=&raw[(bz*17+bx)*16..(bz*17+bx)*16+16];
                    let c0=u16::from_le_bytes([block[8],block[9]]);
                    let c1=u16::from_le_bytes([block[10],block[11]]);
                    let indices=u32::from_le_bytes([
                        block[12],block[13],block[14],block[15],
                    ]);
                    let colors=[rgb565(c0),rgb565(c1)];
                    for py in 0..4{
                        for px_in_block in 0..4{
                            let x=bx*4+px_in_block;
                            let z=bz*4+py;
                            if x>=64||z>=64{continue;}
                            let index=py*4+px_in_block;
                            let rgb=match (indices>>(index*2))&3{
                                0=>colors[0],
                                1=>colors[1],
                                2=>std::array::from_fn(|i|
                                    ((2*colors[0][i] as u16+colors[1][i] as u16)/3) as u8),
                                _=>std::array::from_fn(|i|
                                    ((colors[0][i] as u16+2*colors[1][i] as u16)/3) as u8),
                            };
                            let alpha_byte=block[index/2];
                            let nibble=if index%2==0{alpha_byte&15}else{alpha_byte>>4};
                            let px=(cz+z)*MAP_SIDE+cx+x;
                            self.rgb_bit13[px*3..px*3+3].copy_from_slice(&rgb);
                            self.alpha_bit13[px]=nibble*17;
                        }
                    }
                }
            }
        }
        Ok(())
    }
    /// Copy a span of RGBA tint texels while keeping the diagnostic BC2 alpha.
    fn copy_tint_span(&self, source: u32, start: usize, out: &mut [u8]) {
        out.copy_from_slice(&self.colors[start..start + out.len()]);
        let first = start / 4;
        if source == 0 {
            for (px, &a) in out.chunks_exact_mut(4).zip(&self.alpha_bit13[first..]) {
                px[3] = texture_size::with(a, texture_size::of(px[3]));
            }
            return;
        }
        let rgb = if source == 1 { &self.rgb_bit3 } else { &self.rgb_bit13 };
        for (i, pixel) in (first..).zip(out.chunks_exact_mut(4)) {
            if pixel[..3] == self.baseline_colors[i * 4..i * 4 + 3] {
                pixel[..3].copy_from_slice(&rgb[i * 3..i * 3 + 3]);
            }
            pixel[3] = texture_size::with(self.alpha_bit13[i], texture_size::of(pixel[3]));
        }
    }
    /// Read-only source switch. Preserve alpha from the original BC2 blocks
    /// for diagnostics, even when Bit 3 is used for the visible RGB.
    /// Modified RGB texels are overlaid so editing stays visible in every mode.
    #[cfg(test)]
    fn render_tint(&self,source:u32)->Vec<u8>{
        if !self.colors_ready(){return Vec::new();}
        let mut result = vec![0u8; self.colors.len()];
        self.copy_tint_span(source, 0, &mut result);
        result
    }

    pub fn upload_splat_weights(&self, out: &mut Vec<u8>) {
        out.resize(SPLAT_BYTES, 0);
        upload_interiors(&self.weights, out);
        for cell in 0..self.slots.len() {
            for (x, z) in border_samples() {
                let at = pixel_offset(cell, x, z, SPLAT_CELL_SAMPLES);
                out[at..at + 4].copy_from_slice(&self.splat_edge_weights(cell, x, z));
            }
        }
    }

    pub fn load_weight_overlay(&mut self, weights: Option<Arc<Vec<u8>>>) {
        self.weight_overlay = weights;
    }

    /// Only painted samples replace the native LandPS inputs. Keep the
    /// retained overlay when this painter is rebound to a streamed tile.
    pub fn render_weight_overlay(&self) -> Option<Vec<u8>> {
        let changed = self.weights != self.baseline || self.slots != self.baseline_slots;
        if !changed {
            return self.weight_overlay.as_deref().cloned();
        }
        let mut out = self.weight_overlay.as_deref().cloned().unwrap_or_else(|| vec![0; SPLAT_BYTES]);
        for cell in 0..self.slots.len() {
            for z in 0..CELL_SIDE {
                let src = pixel_offset(cell, 0, z, CELL_SIDE);
                let dst = pixel_offset(cell, 0, z, SPLAT_CELL_SAMPLES);
                let size = CELL_SIDE * 4;
                let current = &self.weights[src..src + size];
                let before = &self.baseline[src..src + size];
                if current != before {
                    for ((new, old), target) in current.chunks_exact(4).zip(before.chunks_exact(4))
                        .zip(out[dst..dst + size].chunks_exact_mut(4)) {
                        if new != old {
                            write_paint_weight(target, new.try_into().unwrap());
                        }
                    }
                }
            }
            for (edge, (x, z)) in border_samples().enumerate() {
                let current = self.splat_edge_weights(cell, x, z);
                let index = cell * SAMPLES_ON_EDGE + edge;
                if self.weight_edges.get(index).is_some_and(|before| *before != current) {
                    let dst = pixel_offset(cell, x, z, SPLAT_CELL_SAMPLES);
                    write_paint_weight(&mut out[dst..dst + 4], current);
                }
            }
        }
        Some(out)
    }

    // A tile stores copies of the next tile's leading samples at x/z = 64.
    // Copy only painted texels. The original signed shader inputs must survive
    // everywhere else, including authored differences along a tile boundary.
    pub(crate) fn streamed_overlay(&self, coords: Option<wildstar_formats::zone::ZoneTileCoords>,
        streaming: &crate::streaming::WorldStreaming, bound: &Self) -> Option<Vec<u8>> {
        let mut out = self.render_weight_overlay();
        let Some(c) = coords else { return out };
        for (dx, dz) in [(1, 0), (0, 1), (1, 1)] {
            let (Some(x), Some(z)) = (c.x.checked_add(dx), c.z.checked_add(dz)) else { continue };
            let other = wildstar_formats::zone::ZoneTileCoords::new(z, x);
            let Some(tile) = streaming.loaded_tiles.get(&other) else { continue };
            let live = if Some(other) == streaming.bound_tile { Some(bound) }
                else { streaming.cross.tiles.get(&other).map(|w| &w.paint) };
            let live = live.filter(|p| p.ready());
            if live.is_none() && tile.splat_weight_overlay.is_none() { continue; }
            self.copy_shared_samples(&mut out, dx != 0, dz != 0, |cell, x, z| {
                let at = pixel_offset(cell, x, z, SPLAT_CELL_SAMPLES);
                let (slots, overlay) = if let Some(p) = live {
                    let i = pixel_offset(cell, x, z, CELL_SIDE);
                    if !p.present[cell] { return None; }
                    if p.weights[i..i+4] != p.baseline[i..i+4] {
                        return Some((p.slots[cell], p.weights[i..i+4].try_into().ok()?));
                    }
                    (p.slots[cell], p.weight_overlay.as_ref()?)
                } else {
                    (tile.raw_area.cells[cell].as_ref()?.layers()?, tile.splat_weight_overlay.as_ref()?)
                };
                let bytes = overlay.get(at..at+4)?;
                bytes.iter().any(|&v| v != 0).then(|| (slots, bytes.try_into().unwrap()))
            });
        }
        out
    }

    fn copy_shared_samples(&self, out: &mut Option<Vec<u8>>, east: bool, south: bool,
        sample: impl Fn(usize, usize, usize) -> Option<([u32; 4], [u8; 4])>) {
        for i in 0..16 {
            let cell = if east { i*16+15 } else { 240+i };
            if !self.present[cell] { continue; }
            for t in 0..=64 {
                let (x, z) = if east { (64, t) } else { (t, 64) };
                let gx = (cell%16)*64+x;
                let gz = (cell/16)*64+z;
                if (gx == MAP_SIDE) != east || (gz == MAP_SIDE) != south { continue; }
                let owner = (gz%MAP_SIDE)/64*16 + (gx%MAP_SIDE)/64;
                let Some((slots, weights)) = sample(owner, gx%64, gz%64) else { continue };
                // Projecting an unsupported layer onto a different material makes a hard line.
                if (0..4).any(|s| weights[s] > UNUSED_WEIGHT && !self.slots[cell].contains(&slots[s])) { continue; }
                let Some(weights) = remap_weights(&weights, slots, self.slots[cell]) else { continue };
                let at = pixel_offset(cell, x, z, SPLAT_CELL_SAMPLES);
                let pixels = out.get_or_insert_with(|| vec![0; SPLAT_BYTES]);
                write_paint_weight(&mut pixels[at..at+4], weights);
            }
        }
    }

    fn splat_edge_weights(&self, cell: usize, x: usize, z: usize) -> [u8; 4] {
        let slots = self.slots[cell];
        let edited = border_owner(cell, x, z).and_then(|(owner, src)| {
            let weights = &self.weights[src..src + 4];
            if self.present[owner] && (weights != &self.baseline[src..src + 4]
                || self.slots[owner] != self.baseline_slots[owner]) {
                return remap_weights(weights, self.slots[owner], slots);
            }
            None
        });
        // At the rim of the tile there is no neighbour to copy from: once the
        // texel beside the edge is painted, the edge follows it. Else a painted
        // area keeps a thin line of the old texture there.
        let edited = edited.or_else(|| {
            if border_owner(cell, x, z).is_some() { return None; }
            let near = pixel_offset(cell, x.min(CELL_SIDE - 1), z.min(CELL_SIDE - 1), CELL_SIDE);
            let weights = self.weights.get(near..near + 4)?;
            (self.present[cell] && weights != self.baseline.get(near..near + 4)?)
                .then(|| weights.try_into().unwrap())
        });
        let edge = if z == CELL_SIDE { CELL_SIDE + x } else { z };
        edited.or_else(|| {
            let authored = self.weight_edges.get(cell * SAMPLES_ON_EDGE + edge)?;
            remap_weights(authored, self.baseline_slots[cell], slots)
        }).unwrap_or_else(|| {
            let near = pixel_offset(cell, x.min(CELL_SIDE - 1), z.min(CELL_SIDE - 1), CELL_SIDE);
            self.weights[near..near + 4].try_into().unwrap()
        })
    }

    pub fn upload_splat_tint(&self, area: &RawArea, source: u32, out: &mut Vec<u8>) {
        out.resize(SPLAT_BYTES, 0);
        for (cell, native) in area.cells.iter().enumerate() {
            for z in 0..CELL_SIDE {
                let src = pixel_offset(cell, 0, z, CELL_SIDE);
                let dst = pixel_offset(cell, 0, z, SPLAT_CELL_SAMPLES);
                self.copy_tint_span(source, src, &mut out[dst..dst + CELL_SIDE * 4]);
            }
            for (edge, (x, z)) in border_samples().enumerate() {
                let at = pixel_offset(cell, x, z, SPLAT_CELL_SAMPLES);
                let mut color = self.color_edges.get(cell * SAMPLES_ON_EDGE + edge).copied()
                    .unwrap_or([128, 128, 128, 0]);
                if source != 0 {
                    let rgb = native.as_ref().and_then(|cell| match source {
                        1 => cell.color_rgb565(x, z),
                        _ => cell.color_bc2(x, z),
                    }).unwrap_or([128; 3]);
                    color[..3].copy_from_slice(&rgb);
                }
                let near = pixel_offset(cell, x.min(CELL_SIDE - 1), z.min(CELL_SIDE - 1), CELL_SIDE);
                let sized = border_owner(cell, x, z).map_or(near, |(_, src)| src);
                color[3] = texture_size::with(color[3], texture_size::of(self.colors[sized + 3]));
                if let Some((owner, src)) = border_owner(cell, x, z) {
                    if self.color_present[owner] && self.colors[src..src + 3] != self.baseline_colors[src..src + 3] {
                        color[..3].copy_from_slice(&self.colors[src..src + 3]);
                    }
                } else {
                    // At the rim of the tile the edge follows a painted texel beside it, as the weights do.
                    if self.color_present[cell] && self.colors[near..near + 3] != self.baseline_colors[near..near + 3] {
                        color[..3].copy_from_slice(&self.colors[near..near + 3]);
                    }
                }
                out[at..at + 4].copy_from_slice(&color);
            }
        }
    }
    pub fn colors_ready(&self)->bool {
        self.ready() && self.colors.len()==MAP_SIDE*MAP_SIDE*4
    }
    pub fn dirty(&self)->bool {
        self.ready() && (self.weights!=self.baseline || self.slots!=self.baseline_slots
            || self.colors!=self.baseline_colors)
    }
    pub fn stroking(&self)->bool{self.stroke.is_some()}
    /// Live weightmap lookup for instanced Clutter preview. Native authoring
    /// remains in-memory; this does not encode uncertain bit19/20 textures.
    pub fn clutter_weight_at(&self,cell:usize,x:usize,z:usize,slot:usize)->Option<f32>{
        if !self.ready() || cell >= self.slots.len() || x > CELL_SIDE || z > CELL_SIDE || slot >= 4 {
            return None;
        }
        let rgba = if x == CELL_SIDE || z == CELL_SIDE {
            self.splat_edge_weights(cell, x, z)
        } else {
            let at = pixel_offset(cell, x, z, CELL_SIDE);
            self.weights[at..at + 4].try_into().unwrap()
        };
        let total=rgba.iter().map(|&v|v as f32).sum::<f32>();
        (total>0.0).then(||rgba[slot] as f32/total)
    }
    /// Reserved for context-sensitive paint toolbar undo state.
    #[allow(dead_code)]
    pub fn can_undo(&self)->bool{!self.undo.is_empty()}
    /// Reserved for context-sensitive paint toolbar redo state.
    #[allow(dead_code)]
    pub fn can_redo(&self)->bool{!self.redo.is_empty()}
    fn snapshot(&self)->Snapshot {
        Snapshot{weights:self.weights.clone(),slots:self.slots.clone(),colors:self.colors.clone()}
    }
    fn push_undo(&mut self, before:Snapshot){
        self.pushes+=1;
        self.undo.push(before);
        if self.undo.len()>MAX_UNDO{self.undo.remove(0);}
        self.redo.clear();
    }
    pub fn begin(&mut self) {
        self.full_cells.clear();
        if self.ready() && self.stroke.is_none() {self.stroke=Some(self.snapshot());}
    }
    pub fn end(&mut self) {
        self.mask=None;
        if let Some(before)=self.stroke.take(){
            if before.weights!=self.weights || before.slots!=self.slots || before.colors!=self.colors {self.push_undo(before);}
        }
    }
    fn restore(&mut self, item:Snapshot){
        let changed_slots=self.slots!=item.slots;
        let changed_weights=self.weights!=item.weights;
        let changed_colors=self.colors!=item.colors;
        self.weights=item.weights;
        self.slots=item.slots;
        self.colors=item.colors;
        if changed_slots{self.rebuild_pending=true;}
        if changed_weights{self.weights_revision=self.weights_revision.wrapping_add(1);}
        if changed_colors{self.colors_revision=self.colors_revision.wrapping_add(1);}
        self.revision=self.revision.wrapping_add(1);
    }
    /// Hand the undo steps to a history that spans several tiles, oldest first.
    pub(crate) fn take_steps(&mut self)->Vec<Snapshot>{ std::mem::take(&mut self.undo) }
    /// Restore a step and return the one that reverses it.
    pub(crate) fn swap_step(&mut self, step:Snapshot)->Snapshot{
        self.end();
        let current=self.snapshot();
        self.restore(step);
        current
    }
    pub fn undo(&mut self)->bool{
        self.end();
        let Some(prev)=self.undo.pop() else{return false;};
        self.redo.push(self.snapshot());
        self.restore(prev);
        true
    }
    pub fn redo(&mut self)->bool{
        self.end();
        let Some(next)=self.redo.pop() else{return false;};
        self.undo.push(self.snapshot());
        self.restore(next);
        true
    }
    #[allow(dead_code)]
    pub fn select_cell(&mut self, cell:usize, slot:usize){
        self.selected_id=self.slots.get(cell).and_then(|s|s.get(slot.min(3))).copied().filter(|&id|id!=0);
    }
    /// Pipette (Alt + Click) for Texture Brush: picks the dominant WorldLayer at `world`.
    pub fn pick_layer_at(&mut self, world: Vec2) -> Option<(usize, usize, u32)> {
        if !self.ready() {
            return None;
        }
        let local = (world - self.origin + Vec2::splat(256.0)) * 2.0;
        if local.x < 0.0 || local.y < 0.0 || local.x >= MAP_SIDE as f32 || local.y >= MAP_SIDE as f32 {
            return None;
        }
        let x = (local.x as usize).min(MAP_SIDE - 1);
        let z = (local.y as usize).min(MAP_SIDE - 1);
        let cell = (z / CELL_SIDE) * 16 + (x / CELL_SIDE);
        if !self.present.get(cell).copied().unwrap_or(false) {
            return None;
        }
        let off = (z * MAP_SIDE + x) * 4;
        let weights = &self.weights[off..off + 4];
        let slots = self.slots[cell];
        let mut best_slot = 0usize;
        let mut best_weight = -1i32;
        for s in 0..4 {
            if slots[s] != 0 && (weights[s] as i32) > best_weight {
                best_weight = weights[s] as i32;
                best_slot = s;
            }
        }
        let picked_id = slots[best_slot];
        if picked_id == 0 {
            return None;
        }
        self.selected_id = Some(picked_id);
        Some((cell, best_slot, picked_id))
    }
    /// Pipette (Alt + Click) for Color Brush: picks the active macro-tint RGB at `world`.
    pub fn pick_color_at(&mut self, world: Vec2, source: u32) -> Option<(usize, [u8; 3])> {
        if !self.colors_ready() {
            return None;
        }
        let local = (world - self.origin + Vec2::splat(256.0)) * 2.0;
        if local.x < 0.0 || local.y < 0.0 || local.x >= MAP_SIDE as f32 || local.y >= MAP_SIDE as f32 {
            return None;
        }
        let x = (local.x as usize).min(MAP_SIDE - 1);
        let z = (local.y as usize).min(MAP_SIDE - 1);
        let cell = (z / CELL_SIDE) * 16 + (x / CELL_SIDE);
        if !self.present.get(cell).copied().unwrap_or(false) {
            return None;
        }
        let px = z * MAP_SIDE + x;
        let off = px * 4;
        let rgb = if source == 0 || self.colors[off..off + 3] != self.baseline_colors[off..off + 3] {
            [self.colors[off], self.colors[off + 1], self.colors[off + 2]]
        } else if source == 1 {
            [self.rgb_bit3[px * 3], self.rgb_bit3[px * 3 + 1], self.rgb_bit3[px * 3 + 2]]
        } else {
            [self.rgb_bit13[px * 3], self.rgb_bit13[px * 3 + 1], self.rgb_bit13[px * 3 + 2]]
        };
        self.color = rgb;
        Some((cell, rgb))
    }
    /// Ensures `cell` has `id` in one of its 4 WorldLayer slots so brush strokes can
    /// cross 32 m cell boundaries seamlessly without hitting an artificial wall.
    /// What `build_native_bytes` needs, to write the painting on another thread.
    pub fn export_copy(&self) -> Self {
        Self {
            origin: self.origin,
            weights: self.weights.clone(), baseline: self.baseline.clone(),
            slots: self.slots.clone(), baseline_slots: self.baseline_slots.clone(),
            colors: self.colors.clone(), baseline_colors: self.baseline_colors.clone(),
            present: self.present.clone(), color_present: self.color_present.clone(),
            weight_edges: self.weight_edges.clone(), color_edges: self.color_edges.clone(),
            ..Self::default()
        }
    }
    /// Sum of the weights of each slot, by cell.
    pub fn slot_totals(&self) -> Vec<[u32; 4]> {
        let mut totals = vec![[0; 4]; self.slots.len()];
        for (i, row) in self.weights.chunks_exact(CELL_SIDE * 4).enumerate() {
            let total = &mut totals[i / 16 / CELL_SIDE * 16 + i % 16];
            for texel in row.chunks_exact(4) {
                for s in 0..4 { total[s] += u32::from(texel[s]); }
            }
        }
        totals
    }
    /// An unassigned slot of the cell, or one no texel of the cell shows.
    fn free_slot(&self, cell: usize) -> Option<usize> {
        let mut peak = [0u8; 4];
        for z in 0..CELL_SIDE {
            let start = pixel_offset(cell, 0, z, CELL_SIDE);
            for texel in self.weights[start..start + CELL_SIDE * 4].chunks_exact(4) {
                for s in 0..4 { peak[s] = peak[s].max(texel[s]); }
            }
        }
        // An empty slot first, but not one that carries the grey of an untextured cell.
        let unused = |s: usize| peak[s] <= UNUSED_WEIGHT;
        (0..4).find(|&s| self.slots[cell][s] == 0 && unused(s))
            .or_else(|| (0..4).filter(|&s| unused(s)).min_by_key(|&s| peak[s]))
    }
    /// No cell of the tile has a texture yet: it still shows the grey of a new AREA.
    pub fn is_greybox(&self) -> bool {
        self.ready() && self.present.iter().any(|&p| p)
            && self.slots.iter().zip(&self.present).all(|(s, &p)| !p || s.iter().all(|&v| v == 0))
    }
    pub fn can_take(&self, cell: usize, id: u32) -> bool {
        self.slots[cell].contains(&id) || self.free_slot(cell).is_some()
    }
    /// Cells under the last strokes that already show four other textures.
    pub fn full_cells(&self) -> usize { self.full_cells.len() }
    fn ensure_cell_layer_slot(&mut self, cell: usize, id: u32) -> Option<usize> {
        if id == 0 || cell >= 256 || !self.present[cell] {
            return None;
        }
        if let Some(slot) = self.slots[cell].iter().position(|&v| v == id) {
            return Some(slot);
        }
        // Never drop a visible layer: replacing one changes the whole cell and leaves
        // hard edges towards its neighbours.
        let Some(target_slot) = self.free_slot(cell) else {
            self.full_cells.insert(cell);
            return None;
        };
        // Redistribute any existing weight in `target_slot` across the remaining 3 slots
        // so existing pixels in `cell` do not visually pop when `target_slot` is reassigned.
        let cx = (cell % 16) * CELL_SIDE;
        let cz = (cell / 16) * CELL_SIDE;
        for lz in 0..CELL_SIDE {
            for lx in 0..CELL_SIDE {
                let off = ((cz + lz) * MAP_SIDE + cx + lx) * 4;
                if self.weights[off + target_slot] > 0 {
                    let mut cur = [0u8; 4];
                    cur.copy_from_slice(&self.weights[off..off + 4]);
                    let next = normalize_channel(cur, target_slot, 0);
                    self.weights[off..off + 4].copy_from_slice(&next);
                }
            }
        }
        self.slots[cell][target_slot] = id;
        self.rebuild_pending = true;
        Some(target_slot)
    }
    /// How much of texture `id` shows at a world position, 0..1.
    pub fn coverage(&self, id: u32, world: Vec2) -> f32 {
        let Some(cell) = self.cell_at(world) else { return 0.0 };
        let Some(slot) = self.slots[cell].iter().position(|&v| v == id) else { return 0.0 };
        let local = (world - self.origin + Vec2::splat(256.0)) * 2.0;
        self.clutter_weight_at(cell, local.x as usize % CELL_SIDE, local.y as usize % CELL_SIDE, slot)
            .unwrap_or(0.0)
    }
    /// Whether no other texture shows more than `id` at a sample of a cell.
    fn is_strongest(&self, id: u32, cell: usize, x: usize, z: usize) -> bool {
        let weight = |slot| self.clutter_weight_at(cell, x, z, slot).unwrap_or(0.0);
        self.slots[cell].iter().position(|&v| v == id)
            .is_some_and(|slot| weight(slot) > 0.0 && (0..4).all(|other| weight(other) <= weight(slot)))
    }
    /// The textures and their shares at a world position of this tile.
    /// The ground colour at a place; none where the tile holds none.
    pub fn color_at(&self, world: Vec2) -> Option<[u8; 3]> {
        if !self.colors_ready() { return None; }
        self.cell_at(world)?;
        let local = (world - self.origin + Vec2::splat(256.0)) * 2.0;
        let (x, z) = (local.x as usize, local.y as usize);
        if x >= MAP_SIDE || z >= MAP_SIDE { return None; }
        let off = (z * MAP_SIDE + x) * 4;
        Some([self.colors[off], self.colors[off + 1], self.colors[off + 2]])
    }
    pub fn texel_at(&self, world: Vec2) -> Option<[(u32, f32); 4]> {
        let cell = self.cell_at(world)?;
        let local = (world - self.origin + Vec2::splat(256.0)) * 2.0;
        let (x, z) = (local.x as usize, local.y as usize);
        if x >= MAP_SIDE || z >= MAP_SIDE { return None; }
        let off = (z * MAP_SIDE + x) * 4;
        Some(std::array::from_fn(|i| (self.slots[cell][i], self.weights[off + i] as f32 / 255.0)))
    }

    /// The vertex colour at a world position of this tile.
    pub fn color_texel(&self, world: Vec2) -> Option<[u8; 4]> {
        let cell = self.cell_at(world)?;
        let local = (world - self.origin + Vec2::splat(256.0)) * 2.0;
        let (x, z) = (local.x as usize, local.y as usize);
        if !self.colors_ready() || !self.color_present[cell] || x >= MAP_SIDE || z >= MAP_SIDE { return None; }
        let off = (z * MAP_SIDE + x) * 4;
        self.colors[off..off + 4].try_into().ok()
    }

    /// Lay copied vertex colours over this tile. Part of a stroke.
    pub fn write_colors(&mut self, (low, high): (Vec2, Vec2),
        source: &dyn Fn(Vec2) -> Option<([u8; 4], f32)>) -> bool {
        if !self.colors_ready() { return false; }
        self.begin();
        let start = self.origin - Vec2::splat(256.0);
        let clamp = |v: f32| (v * 2.0).clamp(0.0, MAP_SIDE as f32) as usize;
        let mut changed = false;
        for z in clamp(low.y - start.y)..clamp(high.y - start.y + 0.5) {
            for x in clamp(low.x - start.x)..clamp(high.x - start.x + 0.5) {
                let cell = z / CELL_SIDE * 16 + x / CELL_SIDE;
                if !self.present[cell] || !self.color_present[cell] { continue; }
                let Some((rgba, blend)) = source(start + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 0.5)
                    else { continue };
                let off = (z * MAP_SIDE + x) * 4;
                // Alpha belongs to the cell and cannot be saved changed.
                for i in 0..3 {
                    let old = self.colors[off + i] as f32;
                    let next = (old + (rgba[i] as f32 - old) * blend.clamp(0.0, 1.0)).round() as u8;
                    if next != self.colors[off + i] { self.colors[off + i] = next; changed = true; }
                }
            }
        }
        if changed {
            self.colors_revision = self.colors_revision.wrapping_add(1);
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    /// Set the texture size: `source` gives the step for a world position. Part of a stroke.
    pub fn size_where(&mut self, range: (Vec2, Vec2), source: &dyn Fn(Vec2) -> Option<u8>) -> bool {
        self.size_dab(range, None, &|at, _| source(at))
    }

    /// The same, knowing the step that lies there, and only where the texture `only` is the strongest.
    pub fn size_dab(&mut self, (low, high): (Vec2, Vec2), only: Option<u32>, source: &dyn Fn(Vec2, u8) -> Option<u8>) -> bool {
        if !self.colors_ready() || !texture_size::allowed() { return false; }
        self.begin();
        let start = self.origin - Vec2::splat(256.0);
        let clamp = |v: f32| (v * 2.0).clamp(0.0, MAP_SIDE as f32) as usize;
        let mut changed = false;
        for z in clamp(low.y - start.y)..clamp(high.y - start.y + 0.5) {
            for x in clamp(low.x - start.x)..clamp(high.x - start.x + 0.5) {
                let cell = z / CELL_SIDE * 16 + x / CELL_SIDE;
                if !self.color_present[cell] || only.is_some_and(|id| !self.is_strongest(id, cell, x % CELL_SIDE, z % CELL_SIDE)) { continue; }
                let now = texture_size::of(self.colors[(z * MAP_SIDE + x) * 4 + 3]);
                let Some(step) = source(start + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 0.5, now) else { continue };
                let alpha = &mut self.colors[(z * MAP_SIDE + x) * 4 + 3];
                let next = texture_size::with(*alpha, step);
                changed |= next != *alpha;
                *alpha = next;
            }
        }
        if changed {
            self.colors_revision = self.colors_revision.wrapping_add(1);
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    fn sizes_changed(&self) -> bool {
        self.colors_ready() && self.colors.chunks_exact(4).zip(self.baseline_colors.chunks_exact(4))
            .any(|(now, was)| texture_size::of(now[3]) != texture_size::of(was[3]))
    }

    /// Lay textures over this tile. `source` gives the textures for a world
    /// position and how far they replace what is there. Part of a stroke.
    /// They come even into a cell that shows four others: the least visible
    /// of those make room.
    pub fn write_texels(&mut self, range: (Vec2, Vec2),
        source: &dyn Fn(Vec2) -> Option<([(u32, f32); 4], f32)>) -> bool {
        self.lay_texels(range, true, source)
    }

    /// The same for a copy: a cell where more than four textures meet keeps the
    /// four that show most, old or new.
    pub fn write_copy(&mut self, range: (Vec2, Vec2),
        source: &dyn Fn(Vec2) -> Option<([(u32, f32); 4], f32)>) -> bool {
        self.lay_texels(range, false, source)
    }

    fn lay_texels(&mut self, (low, high): (Vec2, Vec2), new_first: bool,
        source: &dyn Fn(Vec2) -> Option<([(u32, f32); 4], f32)>) -> bool {
        if !self.ready() { return false; }
        self.begin();
        let start = self.origin - Vec2::splat(256.0);
        let clamp = |v: f32| (v * 2.0).clamp(0.0, MAP_SIDE as f32) as usize;
        let (x0, x1) = (clamp(low.x - start.x), clamp(high.x - start.x + 0.5));
        let (z0, z1) = (clamp(low.y - start.y), clamp(high.y - start.y + 0.5));
        if x0 >= x1 || z0 >= z1 { return false; }
        let mut changed = false;
        for cz in z0 / CELL_SIDE..=(z1 - 1) / CELL_SIDE {
            for cx in x0 / CELL_SIDE..=(x1 - 1) / CELL_SIDE {
                let cell = cz * 16 + cx;
                if !self.present[cell] { continue; }
                changed |= self.lay_cell(cell, (cx * CELL_SIDE).max(x0)..((cx + 1) * CELL_SIDE).min(x1),
                    (cz * CELL_SIDE).max(z0)..((cz + 1) * CELL_SIDE).min(z1), new_first, source);
            }
        }
        if changed {
            self.weights_revision = self.weights_revision.wrapping_add(1);
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    /// First what every texel of the cell should show, then the four textures
    /// it can hold, then the weights: the result does not depend on the order.
    fn lay_cell(&mut self, cell: usize, xs: std::ops::Range<usize>, zs: std::ops::Range<usize>, new_first: bool,
        source: &dyn Fn(Vec2) -> Option<([(u32, f32); 4], f32)>) -> bool {
        let start = self.origin - Vec2::splat(256.0);
        let slots = self.slots[cell];
        let mut texels: Vec<(usize, Vec<(u32, f32)>)> = Vec::new();
        let mut new: HashSet<u32> = HashSet::new();
        for z in zs {
            for x in xs.clone() {
                let Some((layers, blend)) = source(start + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 0.5)
                    else { continue };
                let blend = blend.min(1.0);
                if blend <= 0.0 { continue; }
                let off = (z * MAP_SIDE + x) * 4;
                let mut wanted: Vec<(u32, f32, f32)> = Vec::with_capacity(8);
                let mut add = |id: u32, old: f32, share: f32| match wanted.iter_mut().find(|w| w.0 == id) {
                    Some(found) => { found.1 += old; found.2 += share; }
                    None => wanted.push((id, old, share)),
                };
                for i in 0..4 {
                    let old = self.weights[off + i] as f32 / 255.0;
                    if old > 0.0 { add(slots[i], old, old * (1.0 - blend)); }
                }
                for (id, share) in layers {
                    if share > 0.0 { add(id, 0.0, share * blend); }
                }
                // What already looks like this keeps its exact weights.
                if wanted.iter().all(|w| (w.1 - w.2).abs() < 0.6 / 255.0) { continue; }
                wanted.retain(|w| w.1 > 0.0 || w.2 >= 0.02);
                let total: f32 = wanted.iter().filter(|w| w.0 != 0).map(|w| w.2).sum();
                if total <= 0.0 { continue; }
                new.extend(layers.iter().filter(|l| l.0 != 0 && l.1 * blend >= 0.02).map(|l| l.0));
                texels.push((off, wanted.into_iter().filter(|w| w.0 != 0 && w.2 > 0.0).map(|w| (w.0, w.2 / total)).collect()));
            }
        }
        if texels.is_empty() { return false; }

        // How much of the cell each texture will show. Zero is the grey of new ground.
        let mut shows: Vec<(u32, f32)> = Vec::new();
        let mut add = |id: u32, share: f32| match shows.iter_mut().find(|s| s.0 == id) {
            Some(found) => found.1 += share,
            None => shows.push((id, share)),
        };
        let mut next = texels.iter().peekable();
        for z in 0..CELL_SIDE {
            let row = pixel_offset(cell, 0, z, CELL_SIDE);
            for off in (row..row + CELL_SIDE * 4).step_by(4) {
                if let Some((_, wanted)) = next.next_if(|t| t.0 == off) {
                    for &(id, share) in wanted { add(id, share); }
                } else {
                    for i in 0..4 {
                        if self.weights[off + i] > 0 { add(slots[i], self.weights[off + i] as f32 / 255.0); }
                    }
                }
            }
        }
        shows.sort_by(|a, b| (new_first && new.contains(&b.0)).cmp(&(new_first && new.contains(&a.0)))
            .then(b.1.total_cmp(&a.1)).then(a.0.cmp(&b.0)));
        shows.truncate(4);
        let kept = |id: u32| shows.iter().any(|s| s.0 == id);
        // Textures keep their slot; new ones take an empty one first.
        let mut after = slots;
        let mut open: Vec<usize> = (0..4).filter(|&i| !kept(slots[i]) || slots[..i].contains(&slots[i])).collect();
        open.sort_by_key(|&i| slots[i] != 0);
        let mut open = open.into_iter();
        for &(id, _) in shows.iter().filter(|s| s.0 != 0 && !slots.contains(&s.0)) {
            let Some(slot) = open.next() else { break };
            after[slot] = id;
        }
        let gone: Vec<usize> = (0..4).filter(|&i| after[i] != slots[i]).collect();
        if !gone.is_empty() {
            for z in 0..CELL_SIDE {
                let row = pixel_offset(cell, 0, z, CELL_SIDE);
                for texel in self.weights[row..row + CELL_SIDE * 4].chunks_exact_mut(4) {
                    let lost: f32 = gone.iter().map(|&i| texel[i] as f32).sum();
                    if lost == 0.0 { continue; }
                    let mut share = [0.0; 4];
                    for i in 0..4 { if !gone.contains(&i) { share[i] = texel[i] as f32; } }
                    // Ground that showed nothing else gets what shows most.
                    if share.iter().sum::<f32>() == 0.0 {
                        share[after.iter().position(|&id| id == shows[0].0).unwrap_or(0)] = 1.0;
                    }
                    texel.copy_from_slice(&exact_weights(share));
                }
            }
            self.slots[cell] = after;
            self.full_cells.remove(&cell);
            self.rebuild_pending = true;
        }
        let mut changed = !gone.is_empty();
        for (off, wanted) in texels {
            let mut share = [0.0_f32; 4];
            for (id, part) in wanted {
                if let Some(slot) = after.iter().position(|&s| s == id) { share[slot] += part; }
            }
            if share.iter().sum::<f32>() <= 0.0 { continue; }
            let bytes = exact_weights(share);
            if self.weights[off..off + 4] != bytes {
                self.weights[off..off + 4].copy_from_slice(&bytes);
                changed = true;
            }
        }
        changed
    }
    /// Returns the cell at a hit position; missing cells are not editable.
    pub fn cell_at(&self,world:Vec2)->Option<usize>{
        if !self.ready(){return None;}
        let local=world-self.origin+Vec2::splat(256.0);
        if local.x<0.0||local.y<0.0||local.x>=512.0||local.y>=512.0{return None;}
        let cx=(local.x/32.0) as usize;
        let cz=(local.y/32.0) as usize;
        let i=cz*16+cx;
        self.present.get(i).copied().filter(|b|*b).map(|_|i)
    }
    /// Assign one database WorldLayer to a specific slot of an existing cell.
    /// Never silently replace a second slot with the same id.
    pub fn assign(&mut self,cell:usize,slot:usize,id:u32)->Result<(),String>{
        self.end();
        if !self.ready() || cell>=256 || slot>=4 || !self.present[cell] {
            return Err("Select an editable terrain cell and slot".into());
        }
        if !self.library.iter().any(|l|l.id==id){
            return Err("WorldLayer ID not found in the indexed client".into());
        }
        if self.slots[cell].iter().enumerate().any(|(i,&v)| i!=slot&&v==id) {
            return Err("This WorldLayer is already assigned to another slot in that cell".into());
        }
        if self.slots[cell][slot]==id{return Ok(());}
        let previous=self.snapshot();
        self.slots[cell][slot]=id;
        self.push_undo(previous);
        self.rebuild_pending=true;
        self.weights_revision=self.weights_revision.wrapping_add(1);
        self.revision=self.revision.wrapping_add(1);
        self.selected_id=Some(id);
        Ok(())
    }
    fn cells_in(&self, only: Option<usize>) -> Vec<usize> {
        (0..256).filter(|&c| only.is_none_or(|o| o == c) && self.present.get(c).copied().unwrap_or(false)).collect()
    }

    /// One change of the whole painting as one undo step.
    fn finish_bulk(&mut self, previous: Snapshot) {
        self.push_undo(previous);
        self.rebuild_pending = true;
        self.weights_revision = self.weights_revision.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Swap one texture for another in a cell (or all cells of the tile).
    /// Where the cell already shows `to`, the weights of `from` join it.
    /// Returns how many cells changed.
    pub fn replace_texture(&mut self, from: u32, to: u32, only: Option<usize>) -> Result<usize, String> {
        if !self.library.iter().any(|l| l.id == to) { return Err("WorldLayer ID not found in the indexed client".into()); }
        self.replace_texture_in(from, to, &|cell| only.is_none_or(|o| o == cell))
    }

    /// The same in the cells `wanted` picks, as one undo step.
    pub fn replace_texture_in(&mut self, from: u32, to: u32, wanted: &dyn Fn(usize) -> bool) -> Result<usize, String> {
        self.end();
        if !self.ready() { return Err("No terrain painting loaded.".into()); }
        if from == 0 || to == 0 || from == to { return Err("Choose two different textures.".into()); }
        let previous = self.snapshot();
        let mut changed = 0;
        for cell in self.cells_in(None).into_iter().filter(|&c| wanted(c)) {
            let Some(s) = self.slots[cell].iter().position(|&v| v == from) else { continue };
            if let Some(t) = self.slots[cell].iter().position(|&v| v == to) {
                for z in 0..CELL_SIDE {
                    let at = pixel_offset(cell, 0, z, CELL_SIDE);
                    for px in self.weights[at..at + CELL_SIDE * 4].chunks_exact_mut(4) {
                        px[t] = px[t].saturating_add(px[s]);
                        px[s] = 0;
                    }
                }
                self.slots[cell][s] = 0;
            } else {
                self.slots[cell][s] = to;
            }
            changed += 1;
        }
        if changed == 0 { return Err(format!("#{from} is not painted here.")); }
        self.finish_bulk(previous);
        Ok(changed)
    }

    /// Cover a cell (or all cells of the tile) with one texture.
    pub fn fill_texture(&mut self, id: u32, only: Option<usize>) -> Result<usize, String> {
        self.end();
        if !self.ready() { return Err("No terrain painting loaded.".into()); }
        if !self.library.iter().any(|l| l.id == id) { return Err("WorldLayer ID not found in the indexed client".into()); }
        let previous = self.snapshot();
        let cells = self.cells_in(only);
        for &cell in &cells {
            let slot = self.slots[cell].iter().position(|&v| v == id)
                .or_else(|| self.slots[cell].iter().position(|&v| v == 0)).unwrap_or(0);
            self.slots[cell][slot] = id;
            for z in 0..CELL_SIDE {
                let at = pixel_offset(cell, 0, z, CELL_SIDE);
                for px in self.weights[at..at + CELL_SIDE * 4].chunks_exact_mut(4) {
                    *px.first_chunk_mut::<4>().unwrap() = [0; 4];
                    px[slot] = 255;
                }
            }
        }
        if cells.is_empty() { return Err("No editable cell.".into()); }
        self.finish_bulk(previous);
        Ok(cells.len())
    }

    /// How many cells of the tile show each texture, for the usage overlay.
    pub fn cells_with_full_slots(&self) -> Vec<usize> {
        (0..256).filter(|&c| self.present.get(c).copied().unwrap_or(false)
            && self.slots[c].iter().all(|&v| v != 0)).collect()
    }

    /// Paint a selected WorldLayer ID. Cells without that ID are skipped,
    /// preventing accidental painting of another material on a cell boundary.
    #[allow(dead_code)]
    pub fn brush(&mut self,world:Vec2,id:u32,radius:f32,power:f32,
                 hardness:f32,falloff:f32,dt:f32,restricted_cell:Option<usize>)->bool {
        self.brush_ext(world, id, radius, power, hardness, falloff, dt, restricted_cell, 0, false)
    }
    pub fn brush_ext(&mut self,world:Vec2,id:u32,radius:f32,power:f32,
                 hardness:f32,falloff:f32,dt:f32,restricted_cell:Option<usize>,
                 shape_mode:usize,custom_tip:bool)->bool {
        if !self.ready() || self.stroke.is_none(){return false;}
        let center=(world-self.origin+Vec2::splat(256.0))*2.0;
        let r=(radius*2.0).max(1.0);
        let x0=((center.x-r).floor() as isize).max(0) as usize;
        let x1=((center.x+r).ceil() as isize).min((MAP_SIDE-1) as isize) as usize;
        let z0=((center.y-r).floor() as isize).max(0) as usize;
        let z1=((center.y+r).ceil() as isize).min((MAP_SIDE-1) as isize) as usize;
        // A brush beside the tile must not wrap around.
        if center.x+r<0.0||center.y+r<0.0{return false;}
        if x0>x1||z0>z1{return false;}
        // Full cells next to or under the brush: paint fades out towards them.
        let mut blocked = Vec::new();
        if self.mode == PaintMode::Paint && power > 0.0 && id != 0 {
            let reach = FEATHER_TEXELS as usize;
            for cz in z0.saturating_sub(reach) / CELL_SIDE..=(z1 + reach).min(MAP_SIDE - 1) / CELL_SIDE {
                for cx in x0.saturating_sub(reach) / CELL_SIDE..=(x1 + reach).min(MAP_SIDE - 1) / CELL_SIDE {
                    let cell = cz * 16 + cx;
                    if self.present[cell] && !self.can_take(cell, id) {
                        let min = Vec2::new((cx * CELL_SIDE) as f32, (cz * CELL_SIDE) as f32);
                        blocked.push((min, min + Vec2::splat(CELL_SIDE as f32)));
                        let under_brush = center.clamp(min, min + Vec2::splat(CELL_SIDE as f32));
                        if under_brush.distance(center) < r { self.full_cells.insert(cell); }
                    }
                }
            }
        }
        let mut changed=false;
        // Defer smoothing writes so every neighbour comes from the same dab.
        let mut pending = Vec::new();
        let ceiling = 255.0 * self.coverage_limit.unwrap_or(100) as f32 / 100.0;
        for z in z0..=z1 {
            for x in x0..=x1 {
                let dx = x as f32 + 0.5 - center.x;
                let dz = z as f32 + 0.5 - center.y;
                let d = if shape_mode == 1 {
                    dx.abs().max(dz.abs())
                } else {
                    Vec2::new(dx, dz).length()
                };
                if d>=r{continue;}
                let cell=z/CELL_SIDE*16+x/CELL_SIDE;
                if !self.present[cell] || restricted_cell.is_some_and(|c|c!=cell) {continue;}
                let effective_mode = if power < 0.0 && self.mode == PaintMode::Paint {
                    PaintMode::Erase
                } else {
                    self.mode
                };
                let mut influence=if shape_mode==2{1.0}else{
                    crate::brush_profile::influence(d,r,hardness,falloff)
                };
                if custom_tip {
                    let u = (dx / r) * 0.5 + 0.5;
                    let v = (dz / r) * 0.5 + 0.5;
                    influence *= crate::brush_profile::sample_tip_uv(u, v);
                }
                if let Some(mask)=self.mask.as_ref(){ influence*=crate::shaping::at_texel(mask,x,z); }
                let amount=power.abs().clamp(0.0,2.0)*dt.clamp(0.0,0.1)*influence*450.0;
                if amount<=0.0{continue;}
                let cap = if effective_mode == PaintMode::Paint {
                    let texel = Vec2::new(x as f32 + 0.5, z as f32 + 0.5);
                    blocked.iter().fold(ceiling, |cap, &(min, max)| {
                        cap.min(255.0 * (texel.distance(texel.clamp(min, max)) - 0.5).max(0.0) / FEATHER_TEXELS)
                    })
                } else { 255.0 };
                let slot = if let Some(s) = self.slots[cell].iter().position(|&v| v == id) {
                    s
                } else if effective_mode == PaintMode::Paint && !self.full_cells.contains(&cell) {
                    // A masked or sub-byte dab must never claim a slot.
                    if amount.min(cap) < 0.5 { continue; }
                    let Some(s) = self.ensure_cell_layer_slot(cell, id) else { continue; };
                    changed = true;
                    s
                } else { continue; };
                let off=(z*MAP_SIDE+x)*4;
                let current: [u8; 4] = self.weights[off..off+4].try_into().unwrap();
                let old=current[slot] as f32;
                let new=match effective_mode{
                    PaintMode::Paint => (old+amount).min(cap.max(old)),
                    PaintMode::Erase=>(old-amount).max(0.0),
                    PaintMode::Smooth=>{
                        let mut sum=0f32;
                        let mut count=0f32;
                        for nz in z.saturating_sub(1)..=(z+1).min(MAP_SIDE-1){
                            for nx in x.saturating_sub(1)..=(x+1).min(MAP_SIDE-1){
                                let ncell = (nz / CELL_SIDE) * 16 + (nx / CELL_SIDE);
                                if !self.present[ncell] { continue; }
                                if let Some(nslot) = self.slots[ncell].iter().position(|&v| v == id) {
                                    sum += self.weights[(nz*MAP_SIDE+nx)*4+nslot] as f32;
                                }
                                count += 1.0;
                            }
                        }
                        if count > 0.0 {
                            old+(sum/count-old)*(amount/50.0).clamp(0.0,1.0)
                        } else {
                            old
                        }
                    }
                };
                let goal = new.round() as u8;
                if goal == current[slot] { continue; }
                let mut next = normalize_channel(current, slot, goal);
                // Erasing a pure layer needs a real underlying texture.
                if current[slot] == 255 && goal < 255 {
                    let Some(other) = (0..4).find(|&i| self.slots[cell][i] != 0 && self.slots[cell][i] != id)
                        else { continue; };
                    next = [0; 4];
                    next[slot] = goal;
                    next[other] = 255 - goal;
                }
                if next!=current{
                    if effective_mode == PaintMode::Smooth {
                        pending.push((off, next));
                    } else {
                        self.weights[off..off+4].copy_from_slice(&next);
                    }
                    changed=true;
                }
            }
        }
        for (off, next) in pending { self.weights[off..off+4].copy_from_slice(&next); }
        if changed{
            self.weights_revision=self.weights_revision.wrapping_add(1);
            self.revision=self.revision.wrapping_add(1);
        }
        changed
    }

    /// Paint `id` where `strength` (0..1 by world position) asks for it, as one undo step.
    /// Returns (changed, cells that already show four other textures).
    pub fn paint_where(&mut self, id: u32, strength: &dyn Fn(Vec2) -> f32) -> (bool, usize) {
        if !self.ready() || id == 0 { return (false, 0); }
        self.begin();
        let start = self.origin - Vec2::splat(256.0);
        let mut changed = false;
        for z in 0..MAP_SIDE {
            for x in 0..MAP_SIDE {
                let cell = z / CELL_SIDE * 16 + x / CELL_SIDE;
                if !self.present[cell] { continue; }
                let goal = (strength(start + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                if goal == 0 { continue; }
                let Some(slot) = self.ensure_cell_layer_slot(cell, id) else { continue; };
                let off = (z * MAP_SIDE + x) * 4;
                let mut current = [0u8; 4];
                current.copy_from_slice(&self.weights[off..off + 4]);
                if current[slot] >= goal { continue; }
                self.weights[off..off + 4].copy_from_slice(&normalize_channel(current, slot, goal));
                changed = true;
            }
        }
        if changed {
            self.weights_revision = self.weights_revision.wrapping_add(1);
            self.revision = self.revision.wrapping_add(1);
        }
        let full = self.full_cells.len();
        self.end();
        (changed, full)
    }

    /// Take `id` away where `strength` asks for it; the other textures of the place
    /// fill the gap. Ground that shows nothing else stays. Part of a stroke.
    pub fn fade_where(&mut self, id: u32, strength: &dyn Fn(Vec2) -> f32) -> bool {
        if !self.ready() || id == 0 { return false; }
        self.begin();
        let start = self.origin - Vec2::splat(256.0);
        let mut changed = false;
        for cell in self.cells_in(None) {
            let Some(slot) = self.slots[cell].iter().position(|&v| v == id) else { continue };
            for z in cell / 16 * CELL_SIDE..(cell / 16 + 1) * CELL_SIDE {
                for x in cell % 16 * CELL_SIDE..(cell % 16 + 1) * CELL_SIDE {
                    let off = (z * MAP_SIDE + x) * 4;
                    let now: [u8; 4] = std::array::from_fn(|i| self.weights[off + i]);
                    if now[slot] == 0 || (0..4).all(|i| i == slot || now[i] == 0) { continue; }
                    let share = strength(start + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 0.5).clamp(0.0, 1.0);
                    let goal = (f32::from(now[slot]) * (1.0 - share)).round() as u8;
                    if goal == now[slot] { continue; }
                    self.weights[off..off + 4].copy_from_slice(&normalize_channel(now, slot, goal));
                    changed = true;
                }
            }
        }
        if changed {
            self.weights_revision = self.weights_revision.wrapping_add(1);
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    /// Change the ground colour: `source` gives the colour aimed at, from the one
    /// now, and how far to go. Part of a stroke.
    pub fn color_where(&mut self, (low, high): (Vec2, Vec2),
        source: &dyn Fn(Vec2, [u8; 3]) -> ([u8; 3], f32)) -> bool {
        if !self.colors_ready() { return false; }
        self.begin();
        let start = self.origin - Vec2::splat(256.0);
        let clamp = |v: f32| (v * 2.0).clamp(0.0, MAP_SIDE as f32) as usize;
        let mut changed = false;
        for z in clamp(low.y - start.y)..clamp(high.y - start.y + 0.5) {
            for x in clamp(low.x - start.x)..clamp(high.x - start.x + 0.5) {
                let cell = z / CELL_SIDE * 16 + x / CELL_SIDE;
                if !self.present[cell] || !self.color_present[cell] { continue; }
                let off = (z * MAP_SIDE + x) * 4;
                let now: [u8; 3] = std::array::from_fn(|i| self.colors[off + i]);
                let (goal, share) = source(start + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 0.5, now);
                if share <= 0.0 { continue; }
                for i in 0..3 {
                    let next = (f32::from(now[i]) + (f32::from(goal[i]) - f32::from(now[i])) * share.min(1.0)).round() as u8;
                    changed |= next != now[i];
                    self.colors[off + i] = next;
                }
            }
        }
        if changed {
            self.colors_revision = self.colors_revision.wrapping_add(1);
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    /// Replace the textures of the whole tile by height and slope, as one undo step.
    /// Lighten and darken the colour map in large soft patches, so wide areas
    /// of one texture do not repeat visibly. One undo step.
    pub fn vary_colors(&mut self, strength: f32, size: f32) -> bool {
        if !self.ready() || !self.colors_ready() { return false; }
        self.begin();
        let start = self.origin - Vec2::splat(256.0);
        let mut changed = false;
        for z in 0..MAP_SIDE {
            for x in 0..MAP_SIDE {
                let cell = z / CELL_SIDE * 16 + x / CELL_SIDE;
                if !self.present[cell] || !self.color_present[cell] { continue; }
                // World coordinates, so neighbouring tiles match at the border.
                let world = start + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 0.5;
                let wave = crate::terrain_tools::noise(world, size, crate::terrain_tools::NoiseKind::Fbm);
                let factor = 1.0 + wave * strength;
                let at = (z * MAP_SIDE + x) * 4;
                for k in 0..3 {
                    let value = (f32::from(self.colors[at + k]) * factor).round().clamp(0.0, 255.0) as u8;
                    changed |= value != self.colors[at + k];
                    self.colors[at + k] = value;
                }
            }
        }
        if changed {
            self.colors_revision = self.colors_revision.wrapping_add(1);
            self.revision = self.revision.wrapping_add(1);
        }
        self.end();
        changed
    }

    pub fn auto_splat(&mut self, rules: &crate::terrain_tools::SplatRules,
        height: &dyn Fn(Vec2) -> Option<f32>) -> bool {
        if !self.ready() { return false; }
        if rules.layers[1] == 0 { return false; }
        // The middle texture is the base slot; the same texture must not take two slots.
        let mut slots = [0u32; 4];
        let mut target = [0usize; 4];
        let mut used = 0;
        for band in [1, 0, 2, 3] {
            let id = rules.layers[band];
            if id == 0 { continue; }
            target[band] = slots[..used].iter().position(|&v| v == id).unwrap_or_else(|| {
                slots[used] = id;
                used += 1;
                used - 1
            });
        }
        self.begin();
        let start = self.origin - Vec2::splat(256.0);
        for cell in 0..256 {
            if !self.present[cell] { continue; }
            self.slots[cell] = slots;
            for z in cell / 16 * CELL_SIDE..(cell / 16 + 1) * CELL_SIDE {
                for x in cell % 16 * CELL_SIDE..(cell % 16 + 1) * CELL_SIDE {
                    let at = start + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 0.5;
                    let Some(h) = height(at) else { continue; };
                    let rise = |d: Vec2| (height(at + d).unwrap_or(h) - height(at - d).unwrap_or(h)) * 0.5;
                    let slope = Vec2::new(rise(Vec2::X * 1.0), rise(Vec2::Y * 1.0)).length().atan().to_degrees();
                    let mut weights = [0u8; 4];
                    for (band, weight) in rules.weights(h, slope).into_iter().enumerate() {
                        weights[target[band]] += weight;
                    }
                    let off = (z * MAP_SIDE + x) * 4;
                    self.weights[off..off + 4].copy_from_slice(&weights);
                }
            }
        }
        self.rebuild_pending = true;
        self.weights_revision = self.weights_revision.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
        self.end();
        true
    }

    /// Paint existing WildStar macro-tint RGB without altering the unknown alpha.
    /// Color mode and swatch are editor settings, not new AREA metadata.
    #[allow(dead_code)]
    pub fn color_brush(&mut self,world:Vec2,radius:f32,power:f32,
        hardness:f32,falloff:f32,dt:f32,restricted_cell:Option<usize>)->bool
    {
        self.color_brush_ext(world, radius, power, hardness, falloff, dt, restricted_cell, 0, false)
    }
    pub fn color_brush_ext(&mut self,world:Vec2,radius:f32,power:f32,
        hardness:f32,falloff:f32,dt:f32,restricted_cell:Option<usize>,
        shape_mode:usize,custom_tip:bool)->bool
    {
        if !self.colors_ready() || self.stroke.is_none(){return false;}
        let center=(world-self.origin+Vec2::splat(256.0))*2.0;
        let radius=(radius*2.0).max(1.0);
        let x0=((center.x-radius).floor() as isize).max(0) as usize;
        let x1=((center.x+radius).ceil() as isize).min((MAP_SIDE-1) as isize) as usize;
        let z0=((center.y-radius).floor() as isize).max(0) as usize;
        let z1=((center.y+radius).ceil() as isize).min((MAP_SIDE-1) as isize) as usize;
        // A brush beside the tile must not wrap around.
        if center.x+radius<0.0||center.y+radius<0.0{return false;}
        if x0>x1 || z0>z1{return false;}
        let mut changed=false;
        let mut pending = Vec::new();
        for z in z0..=z1{
            for x in x0..=x1{
                let dx = x as f32 + 0.5 - center.x;
                let dz = z as f32 + 0.5 - center.y;
                let d = if shape_mode == 1 {
                    dx.abs().max(dz.abs())
                } else {
                    Vec2::new(dx, dz).length()
                };
                if d>=radius{continue;}
                let cell=z/64*16+x/64;
                if !self.present[cell] || !self.color_present[cell] ||
                    restricted_cell.is_some_and(|only|only!=cell) {continue;}
                let off=(z*MAP_SIDE+x)*4;
                let mut inf = if shape_mode == 2 {
                    1.0
                } else {
                    crate::brush_profile::influence(d,radius,hardness,falloff)
                };
                if custom_tip {
                    let u = (dx / radius) * 0.5 + 0.5;
                    let v = (dz / radius) * 0.5 + 0.5;
                    inf *= crate::brush_profile::sample_tip_uv(u, v);
                }
                if let Some(mask)=self.mask.as_ref(){ inf*=crate::shaping::at_texel(mask,x,z); }
                let amount=(power.abs().clamp(0.0,2.0)*dt.clamp(0.0,0.1)*15.0*inf)
                    .clamp(0.0,1.0);
                if amount<=0.0{continue;}
                if let ColorMode::Size(brush)=self.color_mode {
                    if brush.only.is_some_and(|id| !self.is_strongest(id,cell,x%64,z%64)) {continue;}
                    let now=texture_size::of(self.colors[off+3]);
                    let before=self.stroke.as_ref().and_then(|s|s.colors.get(off+3)).map_or(now,|&a|texture_size::of(a));
                    let at=self.origin-Vec2::splat(256.0)+Vec2::new(x as f32+0.5,z as f32+0.5)*0.5;
                    let next=brush.dab(at,before,now,inf);
                    if next!=now {self.colors[off+3]=texture_size::with(self.colors[off+3],next); changed=true;}
                    continue;
                }
                let original=[self.colors[off],self.colors[off+1],self.colors[off+2]];
                let target=match self.color_mode{
                    ColorMode::Color=>self.color,
                    ColorMode::Darken=>original.map(|c|((c as f32)*0.4).round() as u8),
                    ColorMode::Lighten=>original.map(|c|(c as f32+(255-c) as f32*0.6).round() as u8),
                    ColorMode::Overlay=>std::array::from_fn(|i|{
                        let a=original[i] as f32/255.0;
                        let b=self.color[i] as f32/255.0;
                        let res=if a<0.5{2.0*a*b}else{1.0-2.0*(1.0-a)*(1.0-b)};
                        (res.clamp(0.0,1.0)*255.0).round() as u8
                    }),
                    ColorMode::Saturate=>{
                        let lum=0.299*original[0] as f32+0.587*original[1] as f32+0.114*original[2] as f32;
                        original.map(|c|(lum+(c as f32-lum)*1.65).clamp(0.0,255.0).round() as u8)
                    },
                    ColorMode::Desaturate=>{
                        let lum=(0.299*original[0] as f32+0.587*original[1] as f32+0.114*original[2] as f32).round().clamp(0.0,255.0) as u8;
                        [lum,lum,lum]
                    },
                    ColorMode::Erase=>[self.baseline_colors[off],self.baseline_colors[off+1],self.baseline_colors[off+2]],
                    ColorMode::Size(_)=>original,
                    ColorMode::Smooth=>{
                        let mut sum=[0u32;3];
                        let mut count=0u32;
                        for nz in z.saturating_sub(1)..=(z+1).min(MAP_SIDE-1){
                            for nx in x.saturating_sub(1)..=(x+1).min(MAP_SIDE-1){
                                let ncell = (nz / 64) * 16 + (nx / 64);
                                if !self.present[ncell] || !self.color_present[ncell] { continue; }
                                let at=(nz*MAP_SIDE+nx)*4;
                                for i in 0..3{sum[i]+=self.colors[at+i] as u32;}
                                count+=1;
                            }
                        }
                        if count > 0 {
                            std::array::from_fn(|i|(sum[i]/count) as u8)
                        } else {
                            original
                        }
                    },
                };
                for i in 0..3{
                    let mut next=(original[i] as f32+
                        (target[i] as f32-original[i] as f32)*amount).round() as u8;
                    // The last few steps of an erase must not stall on rounding.
                    if self.color_mode==ColorMode::Erase&&next==original[i]&&original[i]!=target[i]{
                        next=if original[i]<target[i]{original[i]+1}else{original[i]-1};
                    }
                    if next != original[i] {
                        if self.color_mode == ColorMode::Smooth {
                            pending.push((off+i, next));
                        } else {
                            self.colors[off+i] = next;
                        }
                        changed = true;
                    }
                }
            }
        }
        for (off, next) in pending { self.colors[off] = next; }
        if changed{
            self.colors_revision=self.colors_revision.wrapping_add(1);
            self.revision=self.revision.wrapping_add(1);
        }
        changed
    }

    pub fn native_color_edits(&mut self,area:&RawArea)
        ->Result<(Vec<(usize,usize,Vec<u8>)>,usize),String>
    {
        use wildstar_formats::area::color_write::{
            plan_color_edits,ColorCellEdit,COLOR_BYTES,
        };
        self.end();
        if !self.colors_ready(){return Ok((Vec::new(),0));}
        let mut edits=Vec::new();
        for cell in 0..256{
            if !self.present[cell]{continue;}
            let cx=(cell%16)*64;
            let cz=(cell/16)*64;
            let mut before=Vec::with_capacity(COLOR_BYTES);
            let mut after=Vec::with_capacity(COLOR_BYTES);
            for z in 0..64{
                for x in 0..64{
                    let off=((cz+z)*MAP_SIDE+cx+x)*4;
                    before.extend_from_slice(&self.baseline_colors[off..off+4]);
                    after.extend_from_slice(&self.colors[off..off+3]);
                    after.push(self.baseline_colors[off+3]);
                }
            }
            if before!=after{
                edits.push(ColorCellEdit{index:cell,before,after});
            }
        }
        let cells=edits.len();
        Ok((plan_color_edits(area,&edits)?,cells))
    }

    /// Build changes from just the modified cells; untouched cells and texels
    /// are left exactly as they appeared in the source AREA.
    pub fn native_texture_edits(&mut self,source:&RawArea)
        ->Result<(Vec<(usize,usize,Vec<u8>)>,usize),String>
    {
        use wildstar_formats::area::texture_write::{
            plan_texture_edits_skipping, TextureCellEdit, CELL_RGBA_BYTES,
        };
        self.end();
        if !self.ready(){return Err("No editable terrain splat loaded".into());}
        let mut edits=Vec::new();
        for cell in 0..256 {
            if !self.present[cell]{continue;}
            let changed_slots=self.slots[cell]!=self.baseline_slots[cell];
            let mut before=Vec::with_capacity(CELL_RGBA_BYTES);
            let mut after=Vec::with_capacity(CELL_RGBA_BYTES);
            let cx=(cell%16)*64;
            let cz=(cell/16)*64;
            for z in 0..64 {
                for x in 0..64 {
                    let off=((cz+z)*MAP_SIDE+cx+x)*4;
                    before.extend_from_slice(&self.baseline[off..off+4]);
                    // Weights as they came from a file can miss 255 by their rounding,
                    // and undo brings them back: they must not stop the whole cell.
                    let now=&self.weights[off..off+4];
                    if now==&self.baseline[off..off+4] {after.extend_from_slice(now);}
                    else {after.extend_from_slice(&whole(now));}
                }
            }
            if changed_slots || before!=after {
                edits.push(TextureCellEdit{
                    index:cell,layer_ids:self.slots[cell],
                    weights:after,before,
                });
            }
        }
        let total=edits.len();
        let (patches,skipped)=plan_texture_edits_skipping(source,&edits)?;
        if let Some(first)=skipped.first() {
            self.export_warnings.push(format!(
                "{} cell(s) kept their old texture ({first})",skipped.len()));
        }
        Ok((patches,total))
    }

    /// BC1 is lossy: report where the decompressed layer weights deviate
    /// visibly from the edited preview.
    fn verify_native_weight_fidelity(&self, area:&RawArea)->Result<(),String>{
        const MAX_ERROR:f32=0.20;
        for index in 0..256 {
            if !self.present[index]{continue;}
            let Some(cell)=area.cells[index].as_ref() else {
                return Err("Texture validation: cell missing after export".into());
            };
            let cx=index%16*64;
            let cz=index/16*64;
            let mut affected=false;
            for z in 0..64 {
                for x in 0..64 {
                    let off=((cz+z)*MAP_SIDE+cx+x)*4;
                    if self.baseline[off..off+4]!=self.weights[off..off+4]{
                        affected=true;
                        break;
                    }
                }
                if affected{break;}
            }
            if !affected{continue;}
            for z in 0..64 {
                for x in 0..64 {
                    let off=((cz+z)*MAP_SIDE+cx+x)*4;
                    let actual=cell.gpu_weights(x,z).or_else(||{
                        cell.normalized_weights(x,z)
                            .or_else(||cell.authoring_weights(x,z))
                            .map(|raw|{
                                let total=raw.iter().map(|&w|w as f32).sum::<f32>();
                                if total<=0.0{[1.0,0.0,0.0,0.0]}
                                else{raw.map(|w|w as f32/total)}
                            })
                    }).ok_or("Texture validation: no readable weight block")?;
                    for channel in 0..4 {
                        let expected=self.weights[off+channel] as f32/255.0;
                        if (actual[channel]-expected).abs()>MAX_ERROR{
                            return Err(format!(
                                "texture blend differs by more than 20% at cell {index} \
pixel ({x},{z}), layer {channel}"
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Native color is RGB565 or BC2: compare after decompression and
    /// reject significant lossy deviations instead of silently exporting them.
    fn verify_native_color_fidelity(&self,source:&RawArea,area:&RawArea)->Result<(),String>{
        if !self.colors_ready(){return Ok(());}
        const MAX_COLOR_ERROR:i16=50;
        // Verify opaque BC2 metadata on *every* touched/untouched neighbor
        // block: alpha is unknown and must survive every AREA rewrite exactly.
        for index in 0..256 {
            let from=source.cells.get(index).and_then(Option::as_ref);
            let to=area.cells.get(index).and_then(Option::as_ref);
            if let (Some(before),Some(after))=(
                from.and_then(|c|c.block(13)),
                to.and_then(|c|c.block(13))
            ){
                if before.len()!=after.len()||before.len()%16!=0{
                    return Err(format!("AREA BC2 block layout changed in cell {index}"));
                }
                if before.chunks_exact(16).zip(after.chunks_exact(16))
                    .any(|(a,b)|a[..8]!=b[..8]){
                    return Err(format!(
                        "AREA BC2 alpha changed in cell {index}; refusing unsafe export"
                    ));
                }
            }
        }
        for cell_index in 0..256{
            if !self.present[cell_index]{continue;}
            let (cx,cz)=(cell_index%16*64,cell_index/16*64);
            let mut dirty=false;
            for z in 0..64{
                for x in 0..64{
                    let o=((cz+z)*MAP_SIDE+cx+x)*4;
                    if self.baseline_colors[o..o+3]!=self.colors[o..o+3]{
                        dirty=true;break;
                    }
                }
                if dirty{break;}
            }
            if !dirty{continue;}
            let cell=area.cells[cell_index].as_ref().ok_or("Color validation missing cell")?;
            for z in 0..64{
                for x in 0..64{
                    let o=((cz+z)*MAP_SIDE+cx+x)*4;
                    let actual=cell.terrain_color(x,z).ok_or("Color validation missing RGB data")?;
                    for channel in 0..3{
                        let delta=actual[channel] as i16-self.colors[o+channel] as i16;
                        if delta.abs()>MAX_COLOR_ERROR{
                            return Err(format!(
                                "AREA RGB export diverges by {} at cell {cell_index} pixel ({x},{z}), channel {channel}; export blocked",
                                delta.abs()));
                        }
                    }
                    // If Bit 3 and Bit 13 both exist, terrain_color only
                    // checks Bit 3. Also enforce the output of the independent
                    // Bit 13 BC2 representation on every explicitly painted
                    // pixel, so a hidden BC2 corruption cannot slip through.
                    if self.baseline_colors[o..o+3]!=self.colors[o..o+3] {
                        if let Some(compressed)=cell.color_bc2(x,z) {
                            for channel in 0..3 {
                                let delta=compressed[channel] as i16-
                                    self.colors[o+channel] as i16;
                                if delta.abs()>MAX_COLOR_ERROR {
                                    return Err(format!(
                                        "AREA Bit 13 BC2 RGB error {} at cell {cell_index} ({x},{z}) channel {channel}; export blocked",
                                        delta.abs()
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Validate duplicated 65th samples after all native cell blocks have
    /// been re-encoded and reloaded. Every internal seam sample is checked;
    /// the outer tile edge intentionally remains an independent AREA boundary.
    fn verify_native_edge_samples(&self,exported:&RawArea)->Result<(),String>{
        for index in 0..256{
            if !self.present[index]{continue;}
            let (cx,cz)=(index%16,index/16);
            let adjacent=[
                (cx>0,index.saturating_sub(1),64usize,0usize),
                (cz>0,index.saturating_sub(16),0usize,64usize),
                (cx>0&&cz>0,index.saturating_sub(17),64usize,64usize),
            ];
            for (exists,neighbour,ghost_x,ghost_z) in adjacent {
                if !exists{continue;}
                let Some(cell)=exported.cells.get(neighbour)
                    .and_then(Option::as_ref) else {
                    // There can be sparse AREA tiles. The seam writer will
                    // refuse an edit that needs to update a missing neighbour.
                    continue;
                };
                let source_x=if ghost_x==64{0}else{usize::MAX};
                let source_z=if ghost_z==64{0}else{usize::MAX};
                let count=if ghost_x==64&&ghost_z==64{1}else{64};
                for axis in 0..count{
                    let sx=if source_x==0{0}else{axis};
                    let sz=if source_z==0{0}else{axis};
                    let gx=if ghost_x==64{64}else{axis};
                    let gz=if ghost_z==64{64}else{axis};
                    let src=((cz*64+sz)*MAP_SIDE+cx*64+sx)*4;
                    let weight_dirty=self.weights[src..src+4]!=self.baseline[src..src+4];
                    let color_dirty=self.colors_ready() &&
                        self.colors[src..src+3]!=self.baseline_colors[src..src+3];
                    if weight_dirty {
                        let actual=cell.gpu_weights(gx,gz).or_else(||{
                            cell.normalized_weights(gx,gz)
                                .or_else(||cell.authoring_weights(gx,gz))
                                .map(|raw|{
                                    let sum=raw.iter().map(|&v|v as f32).sum::<f32>();
                                    if sum>0.0{raw.map(|v|v as f32/sum)}
                                    else{[1.0,0.0,0.0,0.0]}
                                })
                        }).ok_or("AREA seam: adjacent weight data unreadable")?;
                        if let Some(expected) = cell.layers().and_then(|ids|
                            remap_weights(&self.weights[src..src+4], self.slots[index], ids)) {
                            for layer in 0..4 {
                                let expected = expected[layer] as f32 / 255.0;
                                if (actual[layer]-expected).abs()>0.20 {
                                    return Err(format!("AREA weight seam error between cells {index} and {neighbour}, layer {layer}"));
                                }
                            }
                        }
                    }
                    if color_dirty {
                        let actual=cell.terrain_color(gx,gz)
                            .ok_or("AREA seam: adjacent color data unreadable")?;
                        for channel in 0..3{
                            let delta=actual[channel] as i16-self.colors[src+channel] as i16;
                            if delta.abs()>50{
                                return Err(format!("AREA color seam error between cells {index} and {neighbour}, channel {channel}"));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Build and validate a native AREA in memory without creating a file.
    /// The bundle exporter uses this to validate ALL tiles before any write.
    pub(crate) fn build_native_bytes(&mut self,source:&RawArea,
        height_edits:&[(usize,usize,f32)])
        ->Result<(Vec<u8>,usize),String>
    {
        // A standalone AREA can have editable heights without a baked
        // WorldLayer atlas. The bundle exporter must still support that
        // height-only case rather than requiring texture paint initialization.
        self.export_warnings.clear();
        let (mut patches,changed_cells)=if self.ready(){
            self.native_texture_edits(source)?
        }else{(Vec::new(),0)};
        let (color_patches,color_cells)=if self.ready(){
            self.native_color_edits(source).unwrap_or_else(|error|{
                self.export_warnings.push(format!("colour painting not written: {error}"));
                (Vec::new(),0)
            })
        }else{(Vec::new(),0)};
        patches.extend(color_patches);
        let resized=self.sizes_changed();
        if height_edits.is_empty() && patches.is_empty() && self.export_warnings.is_empty() && !resized{
            return Err("No height or texture changes to export".into());
        }
        let stage=if height_edits.is_empty(){
            source.clone()
        }else{
            RawArea::from_bytes(source.with_height_changes(height_edits)?)?
        };
        let mut bytes=stage.with_cell_block_changes(&patches)?;
        if resized {
            let steps:Vec<u8>=self.colors.chunks_exact(4).map(|c|texture_size::of(c[3])).collect();
            bytes=texture_size::store(&bytes,&steps)?;
        }
        let reread=RawArea::from_bytes(bytes.clone())?;
        if reread.cell_count()!=source.cell_count()||
            reread.prop_count()!=source.prop_count() {
            return Err("AREA validation failed: terrain cell or prop count changed".into());
        }
        for &(x,z,target) in height_edits {
            let raw=((target+2048.0)*8.0).round().clamp(0.0,65535.0) as u16;
            let cell=(z.min(255)/16)*16+(x.min(255)/16);
            let lx=x-cell%16*16;
            let lz=z-cell/16*16;
            if lx>16||lz>16{
                return Err("AREA height sample validation coordinates invalid".into());
            }
            let after=reread.cells[cell].as_ref()
                .and_then(|c|c.height(lx,lz))
                .ok_or("AREA height sample disappeared during texture export")?;
            if (after-(raw as f32*0.125-2048.0)).abs()>0.0001{
                return Err("AREA texture export altered a height sample".into());
            }
        }
        // All blocks/unknown payloads are validated inside with_cell_block_changes.
        if self.ready(){
            // Lossy results are reported, never a reason to lose the work.
            let checks=[self.verify_native_weight_fidelity(&reread),
                self.verify_native_color_fidelity(source,&reread),
                self.verify_native_edge_samples(&reread)];
            self.export_warnings.extend(checks.into_iter().filter_map(Result::err));
        }
        Ok((bytes,changed_cells+color_cells))
    }

    /// The first visible row/column of a tile is duplicated in the trailing
    /// ghost row/column of its left/top predecessor AREA. Emit only modified
    /// samples and never infer adjacent material slot layouts.
    pub(crate) fn external_border_samples(&self)->Result<[Vec<
        wildstar_formats::area::cross_tile_write::BorderSample>;3],String>
    {
        use wildstar_formats::area::cross_tile_write::{
            BorderSample,BorderWeights,
        };
        if !self.ready(){return Ok([Vec::new(),Vec::new(),Vec::new()]);}
        let mut out=[Vec::new(),Vec::new(),Vec::new()];
        let sample_at=|x:usize,z:usize|->Option<BorderSample>{
            let idx=(z*MAP_SIDE+x)*4;
            let cell=z/64*16+x/64;
            if !self.present[cell]{return None;}
            let changed_weight=self.weights[idx..idx+4]!=self.baseline[idx..idx+4]
                || self.slots[cell]!=self.baseline_slots[cell];
            let changed_rgb=self.colors_ready() &&
                self.colors[idx..idx+3]!=self.baseline_colors[idx..idx+3];
            if !changed_weight && !changed_rgb{return None;}
            Some(BorderSample{
                x,z,
                weights:changed_weight.then(||BorderWeights{
                    layer_ids:self.slots[cell],
                    rgba:self.weights[idx..idx+4].try_into().unwrap(),
                }),
                rgb:changed_rgb.then(||{
                    self.colors[idx..idx+3].try_into().unwrap()
                }),
            })
        };
        for z in 0..MAP_SIDE{
            if let Some(mut s)=sample_at(0,z){
                s.x=MAP_SIDE;
                out[0].push(s);
            }
        }
        for x in 0..MAP_SIDE{
            if let Some(mut s)=sample_at(x,0){
                s.z=MAP_SIDE;
                out[1].push(s);
            }
        }
        if let Some(mut s)=sample_at(0,0){
            s.x=MAP_SIDE;s.z=MAP_SIDE;
            out[2].push(s);
        }
        Ok(out)
    }


    /// Original AREA remains byte-for-byte unchanged: build only a transient
    /// source clone when the user changes slot IDs, for rebaking GPU textures.
    pub fn preview_area(&self,source:&RawArea)->RawArea{
        let mut area=source.clone();
        for (i,cell) in area.cells.iter_mut().enumerate(){
            if let Some(cell)=cell.as_mut(){
                if let Some(block)=cell.blocks.get_mut(1).and_then(Option::as_mut){
                    for (j,id) in self.slots[i].iter().enumerate(){
                        block[j*4..j*4+4].copy_from_slice(&id.to_le_bytes());
                    }
                }
            }
        }
        area
    }
    /// Read the material list again at the next use (the open map's materials changed).
    pub fn reload_library(&mut self){ self.library_root.clear(); }
    pub fn ensure_library(&mut self,client:&ClientFiles){
        if self.library_root==client.root_text || !client.ready(){return;}
        self.library_root=client.root_text.clone();
        self.library=client.index.as_deref().and_then(|index|
            terrain_material::decode_layers(index).ok())
            .map(|table|{
                let mut values:Vec<WorldLayer>=table.into_values().collect();
                values.sort_by(|a,b|a.color_map.to_lowercase().cmp(&b.color_map.to_lowercase()));
                values
            }).unwrap_or_default();
        self.previews.clear();
    }
    pub fn thumb(&mut self,ui:&egui::Ui,client:&ClientFiles,id:u32,path:&str)->Option<egui::TextureHandle>{
        if let Some(handle)=self.previews.get(&id){return Some(handle.clone());}
        let index=client.index.as_deref()?;
        // One file per frame: a page of new textures must not stop the picture.
        let pass=ui.ctx().cumulative_pass_nr();
        if self.preview_pass==pass { ui.ctx().request_repaint(); return None; }
        self.preview_pass=pass;
        let decoded=if crate::own_materials::is_own(path) {
            crate::own_materials::load_colour(path,128).ok()?
        } else {
            let asset=index.resolve(path)?;
            let bytes=std::fs::read(&asset.path).ok()?;
            decode_tex(&bytes,128).ok()?
        };
        let mut pixels=Vec::with_capacity(48*48*4);
        for y in 0..48{
            for x in 0..48{
                let u=x as f32/48.0;
                let v=y as f32/48.0;
                pixels.extend_from_slice(&decoded.sample_wrapped(u,v)[..3]);
                pixels.push(255);
            }
        }
        let handle=ui.ctx().load_texture(format!("world-layer-{id}"),
            egui::ColorImage::from_rgba_unmultiplied([48,48],&pixels),
            egui::TextureOptions::LINEAR);
        self.previews.insert(id,handle.clone());
        Some(handle)
    }
    pub fn cell_slot_average_pct(&self, cell: usize, slot: usize) -> Option<f32> {
        if !self.ready() || cell >= 256 || slot >= 4 {
            return None;
        }
        let cx = (cell % 16) * 64;
        let cz = (cell / 16) * 64;
        let mut sum = 0u64;
        for z in (0..64).step_by(4) {
            for x in (0..64).step_by(4) {
                let off = ((cz + z) * MAP_SIDE + cx + x) * 4;
                sum += self.weights.get(off + slot).copied().unwrap_or(0) as u64;
            }
        }
        Some((sum as f32 / (256.0 * 255.0)) * 100.0)
    }
    pub fn browser(&mut self,ui:&mut egui::Ui,client:&ClientFiles,area:Option<&RawArea>,cell:&mut usize,slot:&mut usize){
        self.ensure_library(client);
        *cell = (*cell).min(255);
        let current_cell = *cell;
        let cell_slots: Option<[u32; 4]> = if self.ready() {
            self.slots.get(current_cell).copied()
        } else {
            area.and_then(|a| a.cells.get(current_cell).and_then(|c| c.as_ref()?.layers()))
        };
        if cell_slots.is_none() && area.is_none() {
            ui.colored_label(egui::Color32::DARK_RED,
                "Open an AREA or Zone to inspect and paint WorldLayer textures.");
            return;
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Cell #{current_cell} (x={}, z={})", current_cell % 16, current_cell / 16)).strong());
            ui.add(egui::DragValue::new(cell).range(0..=255).prefix("Cell "));
        });
        let slots_arr = cell_slots.unwrap_or([0; 4]);
        for i in 0..4 {
            let id = slots_arr[i];
            let layer_meta = self.library.iter().find(|l| l.id == id).cloned();
            let path = layer_meta.as_ref().map(|l| l.color_map.clone()).unwrap_or_default();
            let desc = layer_meta.as_ref()
                .map(|l| l.color_map.rsplit(['/', '\\']).next().unwrap_or(&l.color_map).to_string())
                .unwrap_or_else(|| if id == 0 { "<empty slot>".to_string() } else { format!("WorldLayer #{id}") });
            let pct = self.cell_slot_average_pct(current_cell, i);
            ui.horizontal(|ui|{
                if id != 0 && !path.is_empty() {
                    if let Some(image) = self.thumb(ui, client, id, &path) {
                        ui.add(egui::Image::new((image.id(), egui::vec2(32.0, 32.0))));
                    } else {
                        ui.add_sized([32.0, 32.0], egui::Label::new("[TEX]"));
                    }
                } else {
                    ui.add_sized([32.0, 32.0], egui::Label::new("—"));
                }
                ui.vertical(|ui| {
                    let pct_str = pct.map(|p| format!(" ({p:.0}%)")).unwrap_or_default();
                    if ui.selectable_label(*slot == i, egui::RichText::new(format!("Slot {i}: #{id} {desc}{pct_str}")).strong()).clicked() {
                        *slot = i;
                        if id != 0 { self.selected_id = Some(id); }
                    }
                    if let Some(meta) = layer_meta {
                        let active_clutter: Vec<String> = meta.clutter_ids.iter().copied()
                            .filter(|&cid| cid != 0).map(|cid| format!("#{cid}")).collect();
                        let clutter_str = if active_clutter.is_empty() {
                            "Clutter: none".to_string()
                        } else {
                            format!("Clutter: {}", active_clutter.join(", "))
                        };
                        ui.label(egui::RichText::new(format!(
                            "{:.1} m/tile | Normal: {} | {}",
                            meta.meters_per_tile,
                            if meta.normal_map.is_empty() { "no" } else { "yes" },
                            clutter_str
                        )).small());
                    }
                });
            });
        }
        let mut counts: std::collections::BTreeMap<u32, (usize, usize, usize)> = std::collections::BTreeMap::new();
        if self.ready() {
            for (c_idx, s) in self.slots.iter().enumerate() {
                if !self.present.get(c_idx).copied().unwrap_or(false) { continue; }
                for (s_idx, &id) in s.iter().enumerate() {
                    if id == 0 { continue; }
                    counts.entry(id).or_insert((0, c_idx, s_idx)).0 += 1;
                }
            }
        } else if let Some(raw) = area {
            for (c_idx, cell_opt) in raw.cells.iter().enumerate() {
                if let Some(s) = cell_opt.as_ref().and_then(|c| c.layers()) {
                    for (s_idx, &id) in s.iter().enumerate() {
                        if id == 0 { continue; }
                        counts.entry(id).or_insert((0, c_idx, s_idx)).0 += 1;
                    }
                }
            }
        }
        let mut area_layers: Vec<(u32, usize, usize, usize)> = counts
            .into_iter()
            .map(|(id, (cnt, fc, fs))| (id, cnt, fc, fs))
            .collect();
        area_layers.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        if !area_layers.is_empty() {
            ui.separator();
            egui::CollapsingHeader::new(
                egui::RichText::new(format!("Active AREA Layers ({} in tile)", area_layers.len())).strong(),
            )
            .default_open(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("area-active-layers-scroll")
                    .max_height(190.0)
                    .show(ui, |ui| {
                        for (id, cell_cnt, first_c, first_s) in area_layers {
                            let meta = self.library.iter().find(|l| l.id == id).cloned();
                            let path = meta.as_ref().map(|l| l.color_map.clone()).unwrap_or_default();
                            let name = if path.is_empty() {
                                format!("WorldLayer #{id}")
                            } else {
                                path.rsplit(['/', '\\']).next().unwrap_or(&path).to_string()
                            };
                            ui.horizontal(|ui| {
                                if !path.is_empty() {
                                    if let Some(image) = self.thumb(ui, client, id, &path) {
                                        ui.add(egui::Image::new((image.id(), egui::vec2(30.0, 30.0))));
                                    } else {
                                        ui.add_sized([30.0, 30.0], egui::Label::new("[TEX]"));
                                    }
                                } else {
                                    ui.add_sized([30.0, 30.0], egui::Label::new("[ID]"));
                                }
                                ui.vertical(|ui| {
                                    if ui
                                        .selectable_label(self.selected_id == Some(id), format!("#{id} {name}"))
                                        .on_hover_text("Click to select layer and jump to a cell using it")
                                        .clicked()
                                    {
                                        self.selected_id = Some(id);
                                        if let Some(pos) = slots_arr.iter().position(|&sid| sid == id) {
                                            *slot = pos;
                                        } else {
                                            *cell = first_c;
                                            *slot = first_s;
                                        }
                                    }
                                    let clutter_cnt = meta.as_ref().map(|m| m.clutter_ids.iter().filter(|&&c| c != 0).count()).unwrap_or(0);
                                    ui.label(egui::RichText::new(format!("{cell_cnt} cells | {clutter_cnt} clutter presets")).small());
                                });
                            });
                        }
                    });
            });
        }
        ui.separator();
        ui.label(egui::RichText::new("WorldLayer Database Browser").strong());
        ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Search ID or texture path"));
        let query=self.query.trim().to_lowercase();
        let matching:Vec<(u32,String,String,f32)>=self.library.iter()
            .filter(|l|query.is_empty()||l.id.to_string().contains(&query)||
                l.color_map.to_lowercase().contains(&query))
            .map(|l|(l.id,l.color_map.clone(),l.normal_map.clone(),l.meters_per_tile)).collect();
        let pages=matching.len().div_ceil(PAGE).max(1);
        self.page=self.page.min(pages-1);
        ui.horizontal(|ui|{
            if ui.small_button("Previous").clicked(){self.page=self.page.saturating_sub(1);}
            ui.label(format!("Page {}/{} | {} layers",self.page+1,pages,matching.len()));
            if ui.small_button("Next").clicked(){self.page=(self.page+1).min(pages-1);}
        });
        for (id,path,normal,tiling) in matching.iter().skip(self.page*PAGE).take(PAGE){
            ui.horizontal(|ui|{
                if let Some(image)=self.thumb(ui,client,*id,path){
                    ui.add(egui::Image::new((image.id(),egui::vec2(36.0,36.0))));
                }else{
                    ui.label("[TEX]");
                }
                ui.vertical(|ui|{
                    let name=path.rsplit(['/', '\\']).next().unwrap_or(path);
                    if ui.selectable_label(self.selected_id==Some(*id),
                        format!("#{id} {name}")).clicked(){self.selected_id=Some(*id);}
                    ui.label(egui::RichText::new(format!("{tiling:.1} m/tile | Normal: {}",
                        if normal.is_empty(){"no"}else{"yes"})).small());
                });
            });
        }
        if self.ready() {
            if let Some(id)=self.selected_id {
                if ui.button(format!("Assign WorldLayer #{id} to Slot {} (Cell {current_cell})",*slot)).clicked(){
                    self.error=match self.assign(current_cell,(*slot).min(3),id){
                        Ok(())=>String::new(),Err(e)=>e,
                    };
                }
            }
        }
        if !self.error.is_empty(){ui.colored_label(egui::Color32::DARK_RED,&self.error);}
        ui.separator();
        ui.horizontal(|ui|{
            ui.radio_value(&mut self.mode,PaintMode::Paint,"Paint");
            ui.radio_value(&mut self.mode,PaintMode::Erase,"Erase");
            ui.radio_value(&mut self.mode,PaintMode::Smooth,"Smooth");
        });
        ui.checkbox(&mut self.show_full, "Mark cells with 4 textures")
            .on_hover_text("These cells take no new texture until a slot is freed (Replace, Assign or Erase).");
        if self.mode == PaintMode::Paint {
            let mut percent = self.coverage_limit.unwrap_or(100);
            if ui.add(egui::Slider::new(&mut percent, 1..=100).suffix("%").text("Max coverage"))
                .on_hover_text("Repeated strokes stop at this weight. Stronger existing paint is preserved.").changed() {
                self.coverage_limit = (percent < 100).then_some(percent);
            }
            ui.small("Adds the texture where a slot is free.");
        }
        if self.full_cells() > 0 {
            ui.colored_label(egui::Color32::DARK_RED, format!(
                "Locked: {} cell(s) under the brush already show 4 textures and were not painted. \
                 Erase one of them there, or replace a slot with \"Assign\".", self.full_cells()));
        }
        if let Some(id) = self.selected_id {
            ui.separator();
            egui::CollapsingHeader::new("Free size (editor preview only)").id_salt("paint-free-size").show(ui, |ui| {
            let mut scale = self.layer_scale.get(&id).copied().unwrap_or(1.0);
            let changed = ui.add(egui::Slider::new(&mut scale, 0.25..=8.0).logarithmic(true)
                .text(format!("Texture size of #{id}"))).changed();
            if ui.button("Reset size").clicked() {
                self.layer_scale.remove(&id);
            } else if changed {
                self.layer_scale.insert(id, scale);
            }
            ui.label(egui::RichText::new(
                "Applies to this texture everywhere. The game never sees it: AREA files store no texture scale.").small());
            });
        }
        ui.colored_label(egui::Color32::DARK_RED,
            "Native Save AREA As: height, textures and RGB color (supported blocks only).");
        ui.label(format!("Unsaved texture edits: {}",if self.dirty(){"YES"}else{"no"}));
    }
}

/// The repeat lengths the game has for the texture of `id`, each with one layer
/// that has it; the chosen layer stands for its own size, and layers with the
/// same normal map go first.
fn sizes_of(library: &[WorldLayer], id: u32) -> Vec<(f32, u32)> {
    let Some(chosen) = library.iter().find(|l| l.id == id) else { return Vec::new() };
    let mut same: Vec<&WorldLayer> = library.iter()
        .filter(|l| !l.color_map.is_empty() && l.color_map.eq_ignore_ascii_case(&chosen.color_map)).collect();
    same.sort_by_key(|l| (l.id != id, !l.normal_map.eq_ignore_ascii_case(&chosen.normal_map), l.id));
    let mut sizes: Vec<(f32, u32)> = Vec::new();
    for layer in same {
        if !sizes.iter().any(|s| s.0 == layer.meters_per_tile) {
            sizes.push((layer.meters_per_tile, layer.id));
        }
    }
    sizes.sort_by(|a, b| a.0.total_cmp(&b.0));
    sizes
}

/// Weights that sum up to 255 in the same proportions.
fn whole(weights:&[u8])->[u8;4]{
    let mut out=[weights[0],weights[1],weights[2],weights[3]];
    let sum=out.iter().map(|&w|w as u32).sum::<u32>();
    if sum==255 || sum==0 {return out;}
    for w in &mut out {*w=(*w as u32*255/sum) as u8;}
    let rest=255-out.iter().map(|&w|w as u32).sum::<u32>();
    let most=(0..4).max_by_key(|&i|out[i]).unwrap();
    out[most]+=rest as u8;
    out
}

/// Set selected channel and distribute remaining weight across the other three.
/// For both paint and erase, the total always sums to 255.
/// Shares as weights that are 255 in all, each rounded as little as possible.
fn exact_weights(share: [f32; 4]) -> [u8; 4] {
    let total: f32 = share.iter().sum();
    let exact = share.map(|v| v / total * 255.0);
    let mut out = exact.map(|v| v as u8);
    let mut left = 255 - out.iter().map(|&v| v as i32).sum::<i32>();
    let mut order = [0, 1, 2, 3];
    order.sort_by(|&a, &b| exact[b].fract().total_cmp(&exact[a].fract()));
    for i in order {
        if left <= 0 { break; }
        if share[i] > 0.0 { out[i] = out[i].saturating_add(1); left -= 1; }
    }
    if left > 0 && let Some(most) = (0..4).max_by(|&a, &b| exact[a].total_cmp(&exact[b])) { out[most] = out[most].saturating_add(left as u8); }
    out
}
fn normalize_channel(mut rgba:[u8;4], slot:usize, goal:u8)->[u8;4]{
    let remaining=255u16-goal as u16;
    let original_sum=(0..4).filter(|&i|i!=slot).map(|i|rgba[i] as u16).sum::<u16>();
    let mut sum=0u16;
    for i in 0..4{
        if i==slot{continue;}
        let next=if original_sum==0{
            if i==(slot+1)%4{remaining}else{0}
        }else{
            (rgba[i] as u16*remaining/original_sum).min(remaining)
        };
        rgba[i]=next as u8;
        sum+=next;
    }
    if sum<remaining{
        let other=(0..4).filter(|&i|i!=slot).max_by_key(|&i|rgba[i]).unwrap_or((slot+1)%4);
        rgba[other]=rgba[other].saturating_add((remaining-sum) as u8);
    }
    rgba[slot]=goal;
    rgba
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn a_texture_offers_the_sizes_the_game_has() {
        let layer = |id, color: &str, metres| WorldLayer { id, color_map: color.into(), normal_map: String::new(),
            meters_per_tile: metres, projection: Default::default(), height_blend: None,
            clutter_ids: [0; 4], material_type: 0 };
        let library = [layer(1, "a.tex", 8.0), layer(2, "A.tex", 32.0), layer(3, "a.tex", 8.0), layer(4, "b.tex", 4.0)];
        assert_eq!(sizes_of(&library, 3), [(8.0, 3), (32.0, 2)]);
        assert_eq!(sizes_of(&library, 4), [(4.0, 4)]);
    }

    #[test]
    fn paint_taken_back_is_taken_back_in_the_file_too(){
        use wildstar_formats::area::builder::AreaBuilder;
        let area=RawArea::from_bytes(AreaBuilder::flat(0.0,7).build().unwrap()).unwrap();
        // As rounding leaves them: one too many.
        let old=[128u8,128,0,0].repeat(MAP_SIDE*MAP_SIDE);
        let mut paint=TerrainPaint::default();
        paint.load(&area,&old,Vec2::ZERO).unwrap();
        for cell in &mut paint.slots {*cell=[7,8,9,0];}
        for texel in paint.weights.chunks_exact_mut(4) {texel.copy_from_slice(&[0,0,255,0]);}
        let (bytes,_)=paint.build_native_bytes(&area,&[]).unwrap();
        assert!(paint.export_warnings.is_empty(),"{:?}",paint.export_warnings);
        let painted=RawArea::from_bytes(bytes).unwrap();
        assert_eq!(painted.cells[17].as_ref().unwrap().authoring_weights(5,5),Some([0,0,15,0]));
        // Another working copy of the painted tile, where the old weights come back.
        let now=paint.weights.clone();
        let mut again=TerrainPaint::default();
        again.load(&painted,&now,Vec2::ZERO).unwrap();
        again.weights=old.clone();
        for cell in &mut again.slots {*cell=[7,8,0,0];}
        let (bytes,_)=again.build_native_bytes(&painted,&[]).unwrap();
        assert!(again.export_warnings.is_empty(),"{:?}",again.export_warnings);
        let back=RawArea::from_bytes(bytes).unwrap();
        let cell=back.cells[17].as_ref().unwrap();
        assert_eq!(cell.layers(),Some([7,8,0,0]));
        let weights=cell.authoring_weights(5,5).unwrap();
        assert!(weights[2]==0 && weights[0]+weights[1]==15,"{weights:?}");
    }

    #[test]
    fn all_paint_updates_are_normalized_and_preserve_goal(){
        for slot in 0..4{
            for goal in [0,1,127,254,255]{
                let a=normalize_channel([30,30,30,165],slot,goal);
                assert_eq!(a[slot],goal);
                assert_eq!(a.iter().map(|&v|v as u16).sum::<u16>(),255);
            }
        }
    }
    fn sample_area()->RawArea{
        use wildstar_formats::area::AreaCell;
        let mut blocks=vec![None;32];
        let mut ids=Vec::new();
        for id in [1u32,2,3,4]{ids.extend(id.to_le_bytes());}
        blocks[1]=Some(ids);
        let cell=AreaCell{index:0,flags:1<<1,blocks,subchunks:Vec::new()};
        let mut cells=vec![None;256];
        cells[0]=Some(cell);
        RawArea{version:0,compressed:false,original:Vec::new(),chunks:Vec::new(),
                cells,lod_prefix:None}
    }
    #[test]
    fn splat_corner_uses_authored_samples_and_maps_live_edits_by_world_layer() {
        let mut area = sample_area();
        let mut first = area.cells[0].take().unwrap();
        first.blocks[3] = Some(vec![0; SPLAT_CELL_SAMPLES * SPLAT_CELL_SAMPLES * 2]);
        for cell in [0, 1, 16, 17] {
            let mut record = first.clone();
            record.index = cell;
            if cell == 17 {
                record.blocks[1] = Some([2u32, 1, 3, 4].map(u32::to_le_bytes).concat());
            }
            area.cells[cell] = Some(record);
        }
        let corner = pixel_offset(0, 64, 64, SPLAT_CELL_SAMPLES);
        let trailing_x = pixel_offset(16, 64, 0, SPLAT_CELL_SAMPLES);
        let trailing_z = pixel_offset(1, 0, 64, SPLAT_CELL_SAMPLES);
        let outer = pixel_offset(15, 64, 0, SPLAT_CELL_SAMPLES);
        let mut weights = [255, 0, 0, 0].repeat(SPLAT_MAP_SIDE * SPLAT_MAP_SIDE);
        let mut tint = [128, 128, 128, 51].repeat(SPLAT_MAP_SIDE * SPLAT_MAP_SIDE);
        weights[corner..corner + 4].copy_from_slice(&[150, 105, 0, 0]);
        tint[corner..corner + 4].copy_from_slice(&[100, 110, 120, 85]);
        weights[outer..outer + 4].copy_from_slice(&[118, 137, 0, 0]);

        let mut paint = TerrainPaint::default();
        paint.load(&area, &weights, Vec2::ZERO).unwrap();
        paint.load_colors(&tint, &area).unwrap();
        assert!(paint.render_weight_overlay().is_none());
        let mut gpu_weights = Vec::new();
        let mut gpu_tint = Vec::new();
        paint.upload_splat_weights(&mut gpu_weights);
        paint.upload_splat_tint(&area, 0, &mut gpu_tint);
        assert_eq!(gpu_weights, weights);
        assert_eq!(&gpu_tint[corner..corner + 4], &[100, 110, 120, 85]);

        paint.begin();
        let src = pixel_offset(17, 0, 0, CELL_SIDE);
        paint.weights[src..src + 4].copy_from_slice(&[95, 160, 0, 0]);
        paint.colors[src..src + 3].copy_from_slice(&[80, 90, 100]);
        paint.end();
        paint.upload_splat_weights(&mut gpu_weights);
        paint.upload_splat_tint(&area, 0, &mut gpu_tint);
        let overlay = paint.render_weight_overlay().unwrap();
        for address in [corner, trailing_x, trailing_z] {
            assert_eq!(&gpu_weights[address..address + 4], &[160, 95, 0, 0]);
            assert_eq!(&gpu_tint[address..address + 3], &[80, 90, 100]);
            assert_eq!(&overlay[address..address + 4], &[160, 95, 0, 0]);
        }
        let painted_sample = pixel_offset(17, 0, 0, SPLAT_CELL_SAMPLES);
        assert_eq!(&overlay[painted_sample..painted_sample + 4], &[95, 160, 0, 0]);
        assert_eq!(&overlay[outer..outer + 4], &[0; 4]);
        assert_eq!(paint.clutter_weight_at(0, 64, 64, 0), Some(160.0 / 255.0));
        assert_eq!(gpu_tint[corner + 3], 85);
        assert_eq!(&gpu_weights[outer..outer + 4], &[118, 137, 0, 0]);

        // The streamed tile keeps its render samples when loaded back into the painter.
        let mut rebound = TerrainPaint::default();
        rebound.load(&area, &gpu_weights, Vec2::ZERO).unwrap();
        rebound.load_colors(&gpu_tint, &area).unwrap();
        rebound.load_weight_overlay(Some(Arc::new(overlay.clone())));
        assert_eq!(rebound.render_weight_overlay(), Some(overlay));
        rebound.upload_splat_weights(&mut gpu_weights);
        rebound.upload_splat_tint(&area, 0, &mut gpu_tint);
        assert_eq!(&gpu_weights[corner..corner + 4], &[160, 95, 0, 0]);
        assert_eq!(&gpu_tint[corner..corner + 4], &[80, 90, 100, 85]);

        assert!(paint.undo());
        assert!(paint.render_weight_overlay().is_none());
        paint.upload_splat_weights(&mut gpu_weights);
        paint.upload_splat_tint(&area, 0, &mut gpu_tint);
        assert_eq!(gpu_weights, weights);
        assert_eq!(&gpu_tint[corner..corner + 4], &[100, 110, 120, 85]);
    }
    #[test]
    fn shared_texture_samples_use_world_layer_ids_on_both_axes() {
        let mut p = TerrainPaint::default();
        p.present = vec![true; 256];
        p.slots = vec![[10, 20, 0, 0]; 256];
        let mut overlay = None;
        for (east, south, cell, x, z, owner) in [
            (true, false, 15, 64, 12, 0), (false, true, 240, 13, 64, 0),
            (true, true, 255, 64, 64, 0), (true, false, 15, 64, 64, 16),
        ] {
            p.copy_shared_samples(&mut overlay, east, south, |c, u, v| {
                ((c,u,v) == (owner,x%64,z%64)).then_some(([20, 10, 0, 0], [55,200,0,0]))
            });
            let i = pixel_offset(cell, x, z, SPLAT_CELL_SAMPLES);
            assert_eq!(&overlay.as_ref().unwrap()[i..i+4], &[200,55,0,0]);
        }
        let mut untouched = None;
        p.copy_shared_samples(&mut untouched, true, false, |_,_,_| Some(([30,10,0,0],[150,105,0,0])));
        assert!(untouched.is_none());
    }

    #[test]
    fn paint_at_the_tile_rim_reaches_the_edge_samples() {
        let area = sample_area();
        let weights = [255, 0, 0, 0].repeat(SPLAT_MAP_SIDE * SPLAT_MAP_SIDE);
        let mut paint = TerrainPaint::default();
        paint.load(&area, &weights, Vec2::ZERO).unwrap();
        // Cell 15 ends at the tile rim.
        paint.present[15] = true;
        paint.begin();
        let last = pixel_offset(15, 63, 10, CELL_SIDE);
        paint.weights[last..last + 4].copy_from_slice(&[0, 255, 0, 0]);
        paint.end();
        let overlay = paint.render_weight_overlay().unwrap();
        assert_eq!(overlay_weights(&overlay, 15, 64, 10), Some([0.0, 1.0, 0.0, 0.0]));
        assert_eq!(overlay_weights(&overlay, 15, 63, 10), Some([0.0, 1.0, 0.0, 0.0]));
        assert_eq!(overlay_weights(&overlay, 15, 64, 30), None);
    }
    #[test]
    fn colour_at_the_tile_rim_reaches_the_edge_samples() {
        let area = sample_area();
        let grey = [128, 128, 128, 255].repeat(SPLAT_MAP_SIDE * SPLAT_MAP_SIDE);
        let mut paint = TerrainPaint::default();
        paint.load(&area, &[255, 0, 0, 0].repeat(SPLAT_MAP_SIDE * SPLAT_MAP_SIDE), Vec2::ZERO).unwrap();
        paint.load_colors(&grey, &area).unwrap();
        // Cell 15 ends at the tile rim.
        paint.color_present[15] = true;
        let last = pixel_offset(15, 63, 10, CELL_SIDE);
        paint.colors[last..last + 3].copy_from_slice(&[90, 80, 70]);
        let mut out = Vec::new();
        paint.upload_splat_tint(&area, 0, &mut out);
        let edge = |z: usize| { let at = pixel_offset(15, 64, z, SPLAT_CELL_SAMPLES); [out[at], out[at + 1], out[at + 2]] };
        assert_eq!(edge(10), [90, 80, 70]);
        assert_eq!(edge(30), [128; 3]);
    }
    #[test]
    fn masked_strokes_preserve_slots_and_coverage_is_capped() {
        let mut p = TerrainPaint::default();
        let pixels = [255, 0, 0, 0].repeat(MAP_SIDE * MAP_SIDE);
        p.load(&sample_area(), &pixels, Vec2::ZERO).unwrap();
        let at = Vec2::splat(-247.75);
        let dab = |p: &mut TerrainPaint, id| p.brush(at, id, 3.0, 2.0, 1.0, 0.0, 0.1, None);
        p.begin();
        p.mask = Some(Arc::new(vec![0.0; 257 * 257]));
        assert!(!dab(&mut p, 5));
        p.end();
        assert!(!p.can_undo());
        assert_eq!(p.slots[0], [1, 2, 3, 4]);
        p.coverage_limit = Some(40);
        p.begin();
        for _ in 0..5 { dab(&mut p, 2); }
        let off = (16 * MAP_SIDE + 16) * 4;
        assert_eq!(&p.weights[off..off+4], &[153, 102, 0, 0]);
        p.coverage_limit = Some(10);
        dab(&mut p, 2);
        assert_eq!(p.weights[off+1], 102);
        p.end();
        assert!(p.undo());
        assert_eq!(p.weights, pixels);
    }

    #[test]
    fn smoothing_is_symmetric_for_weights_and_tint() {
        let mut p = TerrainPaint::default();
        let mut area = sample_area();
        let cell = area.cells[0].as_mut().unwrap();
        cell.blocks[3] = Some(vec![0;8450]);
        cell.flags |= 1<<3;
        let mut pixels = [255, 0, 0, 0].repeat(MAP_SIDE * MAP_SIDE);
        let off = (16 * MAP_SIDE + 16) * 4;
        pixels[off..off+4].copy_from_slice(&[0, 255, 0, 0]);
        p.load(&area, &pixels, Vec2::ZERO).unwrap();
        p.load_colors(&pixels, &area).unwrap();
        p.mode = PaintMode::Smooth;
        p.color_mode = ColorMode::Smooth;
        p.begin();
        let at = Vec2::splat(-247.75);
        assert!(p.brush(at, 2, 3.0, 2.0, 1.0, 0.0, 0.1, None));
        assert!(p.color_brush(at, 3.0, 2.0, 1.0, 0.0, 0.1, None));
        for data in [&p.weights, &p.colors] {
            for i in [off-4, off+4, off-4*MAP_SIDE, off+4*MAP_SIDE] {
                assert_eq!(data[i+1], 28);
            }
        }
    }

    #[test]
    fn painting_undo_redo_and_missing_cell_guards(){
        let mut p=TerrainPaint::default();
        let mut pixels=vec![0u8;MAP_SIDE*MAP_SIDE*4];
        for px in pixels.chunks_exact_mut(4){px[0]=255;}
        p.load(&sample_area(),&pixels,Vec2::ZERO).unwrap();
        assert!(p.ready());
        assert_eq!(p.cell_at(Vec2::new(-247.0,-247.0)),Some(0));
        assert_eq!(p.cell_at(Vec2::new(0.0,0.0)),None);
        p.begin();
        assert!(p.brush(Vec2::new(-248.0,-248.0),2,5.0,2.0,0.58,0.3,0.1,None));
        p.end();
        assert!(p.dirty());
        assert!(p.can_undo());
        assert!(p.undo());
        assert!(!p.dirty());
        assert_eq!(p.weights,pixels);
        assert!(p.redo());
        assert!(p.dirty());
        p.begin();
        assert!(!p.brush(Vec2::ZERO,2,4.0,2.0,0.58,0.5,0.1,None));
        p.end();
    }
    #[test]
    fn a_cell_with_four_visible_textures_is_locked_and_the_paint_fades_towards_it(){
        let mut p=TerrainPaint::default();
        let mut pixels=vec![0u8;MAP_SIDE*MAP_SIDE*4];
        for px in pixels.chunks_exact_mut(4){px[0]=255;}
        p.load(&sample_area(),&pixels,Vec2::ZERO).unwrap();
        // Cell 0 shows four textures, its neighbour cell 1 only one.
        p.present[1]=true;
        p.slots[0]=[11,12,13,14];
        p.slots[1]=[11,0,0,0];
        for z in 0..CELL_SIDE { for x in 0..CELL_SIDE {
            let off=(z*MAP_SIDE+x)*4;
            p.weights[off..off+4].copy_from_slice(&[105,50,50,50]);
        }}
        let before=p.weights.clone();
        p.begin();
        for _ in 0..40 { p.brush(Vec2::new(-224.0,-240.0),99,6.0,2.0,1.0,0.5,0.1,None); }
        p.end();
        assert_eq!(p.slots[0],[11,12,13,14]);
        assert_eq!(p.full_cells(),1);
        assert_eq!(&p.weights[..CELL_SIDE*4],&before[..CELL_SIDE*4]);
        let slot=p.slots[1].iter().position(|&v|v==99).unwrap();
        let weight=|x:usize|p.weights[(32*MAP_SIDE+CELL_SIDE+x)*4+slot];
        assert_eq!(weight(0),0,"no hard edge at the locked cell");
        assert!(weight(4)>0 && weight(4)<weight(10));
    }
    #[test]
    fn a_copy_brings_its_texture_into_a_full_cell(){
        let mut p=TerrainPaint::default();
        let mut pixels=vec![0u8;MAP_SIDE*MAP_SIDE*4];
        for px in pixels.chunks_exact_mut(4){px[0]=255;}
        p.load(&sample_area(),&pixels,Vec2::ZERO).unwrap();
        p.slots[0]=[11,12,13,14];
        for z in 0..CELL_SIDE { for x in 0..CELL_SIDE {
            let off=(z*MAP_SIDE+x)*4;
            p.weights[off..off+4].copy_from_slice(&[105,50,50,50]);
        }}
        let start=p.origin-Vec2::splat(256.0);
        let range=(start,start+Vec2::splat(8.0));
        // A copy shows texture 99 alone; all four old ones are visible, the weakest gives way.
        assert!(p.write_texels(range,&|_|Some(([(99,1.0),(0,0.0),(0,0.0),(0,0.0)],1.0))));
        let slot=p.slots[0].iter().position(|&v|v==99).expect("texture 99 in the cell");
        assert_eq!(p.slots[0].iter().filter(|&&v|v!=0).count(),4);
        assert_eq!(p.weights[slot],255);
        // Further away in the cell the old textures still show.
        let far=(CELL_SIDE-1)*4;
        assert!(p.weights[far+p.slots[0].iter().position(|&v|v==11).unwrap()]>0);
        assert_eq!(p.weights[far..far+4].iter().map(|&v|v as u32).sum::<u32>(),255);
        assert_eq!(p.weights[far+slot],0);
    }
    #[test]
    fn a_copy_keeps_the_four_textures_that_show_most(){
        let mut p=TerrainPaint::default();
        let mut pixels=vec![0u8;MAP_SIDE*MAP_SIDE*4];
        for px in pixels.chunks_exact_mut(4){px[0]=255;}
        p.load(&sample_area(),&pixels,Vec2::ZERO).unwrap();
        p.slots[0]=[11,12,13,14];
        for z in 0..CELL_SIDE { for x in 0..CELL_SIDE {
            let off=(z*MAP_SIDE+x)*4;
            p.weights[off..off+4].copy_from_slice(&[105,70,50,30]);
        }}
        let before=p.weights.clone();
        let start=p.origin-Vec2::splat(256.0);
        let whole=(start,start+Vec2::splat(32.0));
        // The same again changes nothing, however soft its edge is.
        assert!(!p.write_copy(whole,&|at|Some((std::array::from_fn(|i|([11,12,13,14][i],[105.,70.,50.,30.][i]/255.0)),
            ((at.x-start.x)/32.0).clamp(0.0,1.0)))));
        assert_eq!(p.weights,before);
        // Half the cell shows 99, a corner of it 98: 99 comes in for the weakest, 98 does not.
        assert!(p.write_copy(whole,&|at|{
            let at=at-start;
            if at.x<16.0 {None} else {Some(([(if at.max_element()>30.0&&at.y>30.0{98}else{99},1.0),(0,0.0),(0,0.0),(0,0.0)],1.0))}
        }));
        assert_eq!(p.slots[0],[11,12,13,99]);
        let texel=|x:usize,z:usize|{let off=(z*MAP_SIDE+x)*4;p.weights[off..off+4].to_vec()};
        assert_eq!(texel(40,10),[0,0,0,255]);
        assert_eq!(texel(10,10).iter().map(|&v|v as u32).sum::<u32>(),255);
        assert_eq!(texel(10,10)[3],0);
    }
    fn grey_tile()->(TerrainPaint,RawArea){
        let mut area=sample_area();
        for cell in area.cells.iter_mut().flatten(){
            cell.blocks[1]=Some(vec![0u8;16]);
        }
        let mut p=TerrainPaint::default();
        let mut pixels=vec![0u8;MAP_SIDE*MAP_SIDE*4];
        for px in pixels.chunks_exact_mut(4){px[0]=255;}
        p.load(&area,&pixels,Vec2::ZERO).unwrap();
        p.library.push(WorldLayer{id:77,color_map:"x.tex".into(),
            normal_map:String::new(),meters_per_tile:4.0,projection:Default::default(),
            height_blend:None,clutter_ids:[0;4],material_type:0});
        (p,area)
    }
    #[test]
    fn the_first_texture_replaces_the_grey_of_a_new_tile(){
        let (mut p,_)=grey_tile();
        assert!(p.is_greybox());
        assert_eq!(p.fill_texture(77,None),Ok(1));
        assert!(!p.is_greybox());
        assert_eq!(p.slots[0][0],77);
        assert_eq!(&p.weights[0..4],&[255,0,0,0]);
    }
    #[test]
    fn a_second_texture_does_not_eat_the_grey_under_it(){
        let (mut p,_)=grey_tile();
        // Grey is slot 0 with full weight; a new texture must take an empty slot, not slot 0.
        let slot=p.ensure_cell_layer_slot(0,77).expect("a slot for 77");
        assert_ne!(slot,0);
        assert_eq!(&p.weights[0..4],&[255,0,0,0]);
        assert_eq!(p.slots[0][slot],77);
    }
    #[test]
    fn layer_assignment_is_per_cell_undoable_and_never_mutates_raw_area(){
        let source=sample_area();
        let mut p=TerrainPaint::default();
        let mut pixels=vec![0u8;MAP_SIDE*MAP_SIDE*4];
        for px in pixels.chunks_exact_mut(4){px[0]=255;}
        p.load(&source,&pixels,Vec2::ZERO).unwrap();
        p.library.push(WorldLayer{id:99,color_map:"x.tex".into(),
            normal_map:String::new(),meters_per_tile:4.0,projection:Default::default(),
            height_blend:None,clutter_ids:[0;4],material_type:0});
        assert!(p.assign(0,2,99).is_ok());
        assert!(p.rebuild_pending);
        assert_eq!(p.preview_area(&source).cells[0].as_ref().unwrap().layers().unwrap()[2],99);
        assert_eq!(source.cells[0].as_ref().unwrap().layers().unwrap()[2],3);
        assert!(p.assign(0,0,99).is_err());
        assert!(p.undo());
        assert_eq!(p.slots[0][2],3);
        assert!(!p.dirty());
    }
    #[test]
    fn replace_and_fill_change_a_cell_and_can_be_undone(){
        let source=sample_area();
        let mut p=TerrainPaint::default();
        let mut pixels=vec![0u8;MAP_SIDE*MAP_SIDE*4];
        for px in pixels.chunks_exact_mut(4){px[0]=200;px[1]=55;}
        p.load(&source,&pixels,Vec2::ZERO).unwrap();
        for id in [11,12,99]{
            p.library.push(WorldLayer{id,color_map:"x.tex".into(),
                normal_map:String::new(),meters_per_tile:4.0,projection:Default::default(),
                height_blend:None,clutter_ids:[0;4],material_type:0});
        }
        p.slots[0]=[11,12,0,0];
        let at=pixel_offset(0,3,3,CELL_SIDE);
        // 11 becomes 99: only the slot changes.
        assert_eq!(p.replace_texture(11,99,Some(0)),Ok(1));
        assert_eq!(p.slots[0],[99,12,0,0]);
        assert!(p.replace_texture(11,99,Some(0)).is_err());
        // 99 into 12, which the cell shows already: the weights join.
        assert_eq!(p.replace_texture(99,12,Some(0)),Ok(1));
        assert_eq!(p.slots[0],[0,12,0,0]);
        assert_eq!(&p.weights[at..at+4],&[0,255,0,0]);
        assert!(p.replace_texture(12,12,None).is_err());
        // Fill: the whole cell is one texture.
        assert_eq!(p.fill_texture(11,Some(0)),Ok(1));
        assert_eq!(p.slots[0],[11,12,0,0]);
        assert_eq!(&p.weights[at..at+4],&[255,0,0,0]);
        assert!(p.undo()&&p.undo()&&p.undo());
        assert_eq!(p.slots[0],[11,12,0,0]);
        assert_eq!(&p.weights[at..at+4],&[200,55,0,0]);
    }
    #[test]
    fn color_brush_undo_redo_and_native_rgb565_plan() {
        let mut source=sample_area();
        let cell=source.cells[0].as_mut().unwrap();
        cell.blocks[3]=Some(vec![0;8450]);
        cell.flags|=1<<3;
        let mut painter=TerrainPaint::default();
        let mut weights=vec![0u8;MAP_SIDE*MAP_SIDE*4];
        for pixel in weights.chunks_exact_mut(4){pixel[0]=255;}
        painter.load(&source,&weights,Vec2::ZERO).unwrap();
        let mut colors=vec![128u8;MAP_SIDE*MAP_SIDE*4];
        for pixel in colors.chunks_exact_mut(4){pixel[3]=255;}
        painter.load_colors(&colors,&source).unwrap();
        painter.color=[200,30,120];
        painter.begin();
        assert!(painter.color_brush(Vec2::new(-248.0,-248.0),4.0,
            2.0,0.58,0.3,0.1,None));
        painter.end();
        assert!(painter.dirty());
        assert_eq!(painter.colors[3],255,"BC2 alpha channel must never be painted");
        let (changes,cells)=painter.native_color_edits(&source).unwrap();
        assert_eq!(cells,1);
        assert_eq!(changes.len(),1);
        assert_eq!(changes[0].1,3);
        assert!(painter.undo());
        assert!(!painter.dirty());
        assert_eq!(painter.colors,colors);
        assert!(painter.redo());
        assert!(painter.dirty());
        // Ctrl: strong dabs take the paint away again, back to the colours the tile was loaded with.
        painter.color_mode=ColorMode::Erase;
        for _ in 0..40{
            painter.begin();
            painter.color_brush(Vec2::new(-248.0,-248.0),4.0,2.0,0.58,0.3,0.1,None);
            painter.end();
        }
        let wrong=painter.colors.iter().zip(&painter.baseline_colors).position(|(a,b)|a!=b);
        assert_eq!(wrong,None,"Erase must restore the loaded colours (first difference at byte {:?}: {:?} vs {:?})",wrong,wrong.map(|i|painter.colors[i]),wrong.map(|i|painter.baseline_colors[i]));
    }
    #[test]
    fn render_source_switches_bit3_and_bit13_without_touching_native_data(){
        let mut area=sample_area();
        let cell=area.cells[0].as_mut().unwrap();
        let mut rgb565=vec![0u8;8450];
        rgb565[..2].copy_from_slice(&0xF800u16.to_le_bytes());
        cell.blocks[3]=Some(rgb565);
        cell.flags|=1<<3;
        let mut bc2=vec![0u8;4624];
        bc2[0]=0xF2; // first alpha=2/15, second alpha=15/15
        bc2[8..10].copy_from_slice(&0x07E0u16.to_le_bytes()); // green
        cell.blocks[13]=Some(bc2);
        cell.flags|=1<<13;
        let mut paint=TerrainPaint::default();
        let mut weights=vec![0u8;MAP_SIDE*MAP_SIDE*4];
        for px in weights.chunks_exact_mut(4){px[0]=255;}
        paint.load(&area,&weights,Vec2::ZERO).unwrap();
        let mut pixels=vec![128u8;MAP_SIDE*MAP_SIDE*4];
        pixels[0..3].copy_from_slice(&[255,0,0]); // Auto uses bit3
        paint.load_colors(&pixels,&area).unwrap();
        assert_eq!(&paint.render_tint(0)[..4],&[255,0,0,34]);
        assert_eq!(&paint.render_tint(1)[..4],&[255,0,0,34]);
        assert_eq!(&paint.render_tint(2)[..4],&[0,255,0,34]);
        assert_eq!(paint.render_tint(2)[7],255);
        assert!(!paint.dirty(),"Preview selection must not change native data");
        paint.color=[42,61,103];
        paint.begin();
        assert!(paint.color_brush(Vec2::new(-255.5,-255.5),2.0,2.0,0.58,0.4,0.1,None));
        paint.end();
        let edited=paint.render_tint(2);
        assert_eq!(&edited[0..3],&paint.colors[0..3]);
        assert_eq!(edited[3],34);
        assert!(paint.dirty());
    }
    #[test]
    fn bulk_color_decode_matches_native_texel_accessors(){
        let mut area=sample_area();
        {
            let cell=area.cells[0].as_mut().unwrap();
            let rgb565=(0..8450).map(|i|(i*37+11) as u8).collect();
            let bc2=(0..4624).map(|i|(i*53+7) as u8).collect();
            cell.blocks[3]=Some(rgb565);
            cell.blocks[13]=Some(bc2);
            cell.flags|=(1<<3)|(1<<13);
        }
        let cell=area.cells[0].as_ref().unwrap();
        let mut paint=TerrainPaint::default();
        let mut weights=vec![0u8;MAP_SIDE*MAP_SIDE*4];
        for px in weights.chunks_exact_mut(4){px[0]=255;}
        paint.load(&area,&weights,Vec2::ZERO).unwrap();
        paint.load_colors(&weights,&area).unwrap();
        for z in 0..64{
            for x in 0..64{
                let px=z*MAP_SIDE+x;
                assert_eq!(&paint.rgb_bit3[px*3..px*3+3],
                    &cell.color_rgb565(x,z).unwrap(),"RGB565 ({x},{z})");
                assert_eq!(&paint.rgb_bit13[px*3..px*3+3],
                    &cell.color_bc2(x,z).unwrap(),"BC2 RGB ({x},{z})");
                assert_eq!(paint.alpha_bit13[px],
                    cell.bc2_color_alpha(x,z).unwrap(),"BC2 alpha ({x},{z})");
            }
        }
    }
    #[test]
    fn editing_requires_a_valid_tile(){
        let mut p=TerrainPaint::default();
        assert!(!p.ready());
        p.begin();
        assert!(!p.brush(Vec2::ZERO,0,5.0,1.0,0.58,0.5,0.016,None));
        assert!(!p.dirty());
        assert!(!p.undo());
    }
}
