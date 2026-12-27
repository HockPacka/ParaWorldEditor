//! The "Water" tool: put flat water into the cells of the open tile, or take
//! it away.
//!
//! A change shows at once and is applied again to the bytes when saving, so the
//! depths follow the terrain as it is then.
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy_egui::egui;
use wildstar_formats::area::RawArea;
use wildstar_formats::area::water_write::{CellWater, Chunk, WaterStyle, along_river, tile_origin};

/// The water that cells had, by tile, oldest first.
type Before = Vec<(PathBuf, BTreeMap<usize, CellWater>)>;

struct TileEdit {
    cells: BTreeMap<usize, CellWater>,
    /// The water each of those cells had when first touched.
    originals: BTreeMap<usize, Vec<Chunk>>,
    /// The tile with the edits.
    bytes: Vec<u8>,
}

#[derive(Default)]
pub struct WaterTool {
    pub open: bool,
    /// Draw water without the editor's tint.
    pub true_look: bool,
    /// Left clicks in the 3D view set (or remove) water.
    pub click: bool,
    /// The cell the mouse is held on, set by the viewport every frame.
    pub stroke: Option<usize>,
    last_stroke: Option<usize>,
    remove: bool,
    preset: usize,
    /// A surface taken over from a cell, instead of a preset.
    picked: Option<WaterStyle>,
    height: Option<f32>,
    radius: usize,
    whole_tile: bool,
    edits: HashMap<PathBuf, TileEdit>,
    message: String,
    /// What the cells had before each step, and the step still being made.
    undo: Vec<Before>,
    redo: Vec<Before>,
    running: Before,
    /// Counts the steps, for the history.
    pub pushes: u64,
    /// Tile whose water surfaces have to be drawn again.
    pub refresh: Option<PathBuf>,
    /// Further tiles waiting for the same, one per frame.
    pub redraw: Vec<PathBuf>,
}

impl WaterTool {
    /// Changes with the content of the edits, 0 for none.
    pub fn mark(&self) -> u64 { crate::file_menu::mark(self.edits.iter().map(|(p, e)| (p, &e.bytes))) }
    pub fn forget(&mut self) {
        self.edits.clear();
        for steps in [&mut self.undo, &mut self.redo] { steps.clear(); }
        self.running.clear();
    }

    /// File what was changed since the last call as one undo step.
    pub fn end_step(&mut self) {
        if self.running.is_empty() { return; }
        self.undo.push(std::mem::take(&mut self.running));
        if self.undo.len() > 64 { self.undo.remove(0); }
        self.redo.clear();
        self.pushes += 1;
    }

    /// Whether clicks in the view belong to this tool.
    pub fn takes_clicks(&self) -> bool {
        self.open && self.click
    }

    /// Apply the water to composed tiles, and add edited tiles that have no
    /// other change.
    pub fn add_to_tiles(&self, tiles: &mut Vec<(PathBuf, Vec<u8>, String)>, errors: &mut Vec<String>) {
        for (path, edit) in &self.edits {
            if !tiles.iter().any(|t| &t.0 == path) {
                tiles.push((path.clone(), edit.bytes.clone(), String::new()));
            }
            let tile = tiles.iter_mut().find(|t| &t.0 == path).unwrap();
            match patch(path, &tile.1, &edit.cells) {
                Ok(bytes) => {
                    tile.1 = bytes;
                    if !tile.2.is_empty() {
                        tile.2.push_str(", ");
                    }
                    tile.2.push_str(&format!("water of {} cells", edit.cells.len()));
                }
                Err(error) => errors.push(format!("{}: {error}", path.display())),
            }
        }
    }

    /// The same for a single tile being saved.
    pub fn apply(&self, source: &Path, bytes: Vec<u8>, summary: &mut String) -> Result<Vec<u8>, String> {
        let Some(edit) = self.edits.get(source) else { return Ok(bytes) };
        summary.push_str(&format!(", water of {} cells", edit.cells.len()));
        patch(source, &bytes, &edit.cells)
    }

    /// Change the water of `cells` and return the tile as it now is. `heights`
    /// are the unsaved terrain edits of the tile.
    fn change(&mut self, path: &Path, area: &RawArea, heights: &[(usize, usize, f32)],
        cells: BTreeMap<usize, CellWater>) -> Result<(RawArea, usize), String> {
        let origin = tile_origin(path).ok_or("The file name has no tile position (Name.ZZXX.area).")?;
        // Depths and dry cells come from the terrain as edited, but only the
        // water goes into the tile in memory.
        let ground = if heights.is_empty() { area.clone() }
            else { RawArea::from_bytes(area.with_height_changes(heights)?)? };
        let (bytes, dry) = ground.with_water(origin, &cells)?;
        let wet = RawArea::from_bytes(bytes)?;
        let chunks = cells.keys()
            .map(|&i| (i, CellWater::Chunks(wet.cells[i].as_ref().map(|c| c.water_chunks()).unwrap_or_default())))
            .collect();
        let after = crate::data_tool::reread(area, area.with_water(origin, &chunks)?.0)?;
        let edit = self.edits.entry(path.to_path_buf()).or_insert_with(|| TileEdit {
            cells: BTreeMap::new(),
            originals: BTreeMap::new(),
            bytes: Vec::new(),
        });
        let mut before = BTreeMap::new();
        for (i, water) in cells {
            let chunks = area.cells[i].as_ref().map(|c| c.water_chunks()).unwrap_or_default();
            edit.originals.entry(i).or_insert_with(|| chunks.clone());
            before.insert(i, edit.cells.insert(i, water).unwrap_or(CellWater::Chunks(chunks)));
        }
        self.running.push((path.to_path_buf(), before));
        edit.bytes = after.original.clone();
        Ok((after, dry))
    }

    /// Change water while keeping what else is in these cells.
    pub fn join(&mut self, path: &Path, area: &RawArea, heights: &[(usize, usize, f32)], cells: BTreeMap<usize, CellWater>)
        -> Result<RawArea, String> {
        let known = self.edits.get(path);
        let cells = cells.into_iter().map(|(i, water)| {
            let mut steps = match known.and_then(|e| e.cells.get(&i)) {
                Some(CellWater::Steps(steps)) if steps.len() < 8 => steps.clone(),
                Some(CellWater::Steps(_)) | None =>
                    vec![CellWater::Chunks(area.cells[i].as_ref().map(|c| c.water_chunks()).unwrap_or_default())],
                Some(other) => vec![other.clone()],
            };
            steps.push(water);
            (i, CellWater::Steps(steps))
        }).collect();
        self.change(path, area, heights, cells).map(|(area, _)| area)
    }

    /// Put a river into a tile: the cells the band touches get its surface.
    pub fn add_river(&mut self, path: &Path, area: &RawArea, heights: &[(usize, usize, f32)],
        samples: Arc<Vec<[f32; 3]>>, half_widths: Arc<Vec<f32>>) -> Result<Option<RawArea>, String> {
        let origin = tile_origin(path).ok_or("The file name has no tile position (Name.ZZXX.area).")?;
        let style = self.picked.unwrap_or_else(|| WaterStyle::presets()[2].1);
        let widest = half_widths.iter().fold(0.0, |a: f32, &b| a.max(b));
        let cells: BTreeMap<usize, CellWater> = (0..256_usize)
            .filter(|&i| area.cells[i].is_some())
            .filter(|&i| {
                let x = origin[0] + (i % 16) as f32 * 32.0 + 16.0;
                let z = origin[1] + (i / 16) as f32 * 32.0 + 16.0;
                // Half the cell diagonal beyond the band.
                along_river(&samples, x, z).is_some_and(|(_, side, _)| side.abs() <= widest + 23.0)
            })
            .map(|i| (i, CellWater::River { samples: samples.clone(), half_widths: half_widths.clone(), style }))
            .collect();
        if cells.is_empty() { return Ok(None); }
        self.change(path, area, heights, cells).map(|(area, _)| Some(area))
    }

    fn style(&self) -> WaterStyle {
        self.picked.unwrap_or_else(|| WaterStyle::presets()[self.preset.min(5)].1)
    }
}

/// Heights of the open tile that differ from those in `area`. The changes `edit`
/// knows begin at the last save, while `area` can still hold older ground.
pub fn unsaved(area: &RawArea, edit: &crate::terrain_edit::TerrainEdit) -> Vec<(usize, usize, f32)> {
    crate::terrain_extras::height_changes(area, edit.grid().as_ref().map(|g| &g.heights[..]))
}

/// The loaded tiles with their unsaved heights, and whether one is open for editing.
pub fn tiles(edit: &crate::terrain_edit::TerrainEdit, streaming: &crate::streaming::WorldStreaming, loaded: &crate::LoadedArea)
    -> Vec<(PathBuf, Arc<RawArea>, Vec<(usize, usize, f32)>, bool)> {
    if streaming.active_map.is_none() {
        return edit.source.clone().zip(loaded.tile.as_ref()).map(|(path, area)| (path, Arc::new(area.clone()), unsaved(area, edit), true))
            .into_iter().collect();
    }
    streaming.loaded_tiles.values().map(|t| {
        let open = edit.source.as_deref() == Some(t.path.as_path());
        let heights = if open && edit.is_ready() { unsaved(&t.raw_area, edit) } else {
            crate::terrain_extras::height_changes(&t.raw_area, t.cached_heights.as_ref().map(|g| &g.heights[..]))
        };
        (t.path.clone(), t.raw_area.clone(), heights, open)
    }).collect()
}

/// Show a tile whose water was changed.
pub fn put(tool: &mut WaterTool, path: &Path, after: RawArea, open: bool, streaming: &mut crate::streaming::WorldStreaming,
    loaded: &mut crate::LoadedArea) {
    streaming.replace_area(path, &after);
    if open { loaded.tile = Some(after); }
    if !tool.redraw.iter().any(|p| p == path) { tool.redraw.push(path.to_owned()); }
}

/// Take the last change of water back, or bring it again.
pub fn step(forward: bool, state: &mut crate::ParaWorldState, edit: &crate::terrain_edit::TerrainEdit,
    streaming: &mut crate::streaming::WorldStreaming, loaded: &mut crate::LoadedArea) -> crate::history::Outcome {
    use crate::history::Outcome;
    let tool = &mut state.water_tool;
    tool.end_step();
    let Some(group) = (if forward { tool.redo.pop() } else { tool.undo.pop() }) else { return Outcome::Gone };
    let all_there = |tiles: &[(PathBuf, Arc<RawArea>, Vec<(usize, usize, f32)>, bool)]|
        group.iter().all(|(path, _)| tiles.iter().any(|t| &t.0 == path));
    if !all_there(&tiles(edit, streaming, loaded)) {
        if forward { tool.redo.push(group) } else { tool.undo.push(group) }
        return Outcome::Blocked;
    }
    for (path, cells) in group.into_iter().rev() {
        // Read again: a tile can be in the step twice.
        let Some((_, area, heights, open)) = tiles(edit, streaming, loaded).into_iter().find(|t| t.0 == path) else { continue };
        match tool.change(&path, &area, &heights, cells) {
            Ok((after, _)) => put(tool, &path, after, open, streaming, loaded),
            Err(error) => tool.message = error,
        }
    }
    let inverse = std::mem::take(&mut tool.running);
    if forward { tool.undo.push(inverse) } else { tool.redo.push(inverse) }
    Outcome::Done
}

fn patch(path: &Path, bytes: &[u8], cells: &BTreeMap<usize, CellWater>) -> Result<Vec<u8>, String> {
    let origin = tile_origin(path).ok_or("no tile position in the file name")?;
    Ok(RawArea::from_bytes(bytes.to_vec())?.with_water(origin, cells)?.0)
}

/// The cells of the tile within `radius` of `centre`, or all of them.
fn covered(area: &RawArea, centre: usize, radius: Option<usize>) -> Vec<usize> {
    let (cx, cz) = (centre % 16, centre / 16);
    (0..256_usize)
        .filter(|&i| radius.is_none_or(|r| (i % 16).abs_diff(cx) <= r && (i / 16).abs_diff(cz) <= r))
        .filter(|&i| area.cells[i].is_some())
        .collect()
}

/// Lowest ground of a cell, with the unsaved terrain edits.
fn lowest(area: &RawArea, cell: usize, heights: &[(usize, usize, f32)]) -> Option<f32> {
    let edited: HashMap<(usize, usize), f32> = heights.iter().map(|&(x, z, h)| ((x, z), h)).collect();
    let block = area.cells[cell].as_ref()?;
    let (ox, oz) = (cell % 16 * 16, cell / 16 * 16);
    (0..=16).flat_map(|z| (0..=16).map(move |x| (x, z)))
        .filter_map(|(x, z)| edited.get(&(ox + x, oz + z)).copied().or_else(|| block.height(x, z)))
        .reduce(f32::min)
}

/// Draw the tool and handle clicks in the view. Returns the tile as it now is
/// when something was changed.
pub fn panel(ui: &mut egui::Ui, this: &mut WaterTool, selected_cell: usize,
    tile: Option<(&Path, &RawArea)>, heights: &[(usize, usize, f32)]) -> Option<RawArea> {
    let stroke = this.stroke.take();
    // A drag over many cells is one step.
    if stroke.is_none() { this.end_step(); }
    if !this.open {
        return None;
    }
    let selected = selected_cell.min(255);
    // Cells to fill or empty now, and whether to empty them.
    let mut wanted: Option<(Vec<usize>, bool)> = None;
    let mut revert = false;
    (|ui: &mut egui::Ui| {
            let Some((path, area)) = tile else {
                ui.label("Open an AREA or a zone first.");
                return;
            };
            let here = area.cells[selected].as_ref().and_then(|c| c.water_style());
            ui.label(match here {
                Some((height, _)) => format!("Cell {selected}: water at {height:.2} m"),
                None => format!("Cell {selected}: no water"),
            });
            if let Some(low) = lowest(area, selected, heights) {
                ui.label(format!("Lowest ground of the cell: {low:.2} m"));
            }
            ui.separator();
            let presets = WaterStyle::presets();
            let current = if this.picked.is_some() { "Taken from a cell" }
                else { presets[this.preset.min(5)].0 };
            egui::ComboBox::from_label("Kind").selected_text(current).show_ui(ui, |ui| {
                for (i, (name, _)) in presets.iter().enumerate() {
                    if ui.selectable_label(this.picked.is_none() && this.preset == i, *name).clicked() {
                        (this.preset, this.picked) = (i, None);
                    }
                }
            });
            if ui.add_enabled(here.is_some(), egui::Button::new("Take kind and height from this cell")).clicked()
                && let Some((height, style)) = here {
                (this.height, this.picked) = (Some(height), Some(style));
            }
            let low = lowest(area, selected, heights);
            let mut height = this.height.unwrap_or_else(|| low.map_or(0.0, |l| l + 1.0));
            ui.horizontal(|ui| {
                ui.label("Water height");
                if ui.add(egui::DragValue::new(&mut height).speed(0.1).suffix(" m")).changed() {
                    this.height = Some(height);
                }
                if ui.button("Cell ground + 1 m").clicked()
                    && let Some(low) = low {
                    this.height = Some(low + 1.0);
                }
            });
            ui.add_enabled(!this.whole_tile,
                egui::Slider::new(&mut this.radius, 0..=7).text("radius (cells of 32 m)"));
            ui.checkbox(&mut this.whole_tile, "Whole tile");
            ui.separator();
            ui.checkbox(&mut this.click, "Set with the left mouse button in the view");
            if this.click {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut this.remove, false, "add water");
                    ui.radio_value(&mut this.remove, true, "remove water");
                });
            }
            let radius = (!this.whole_tile).then_some(this.radius);
            ui.horizontal(|ui| {
                if ui.button("Fill").clicked() {
                    this.height = Some(height);
                    wanted = Some((covered(area, selected, radius), false));
                }
                if ui.button("Remove").clicked() {
                    wanted = Some((covered(area, selected, radius), true));
                }
                if ui.add_enabled(this.edits.contains_key(path), egui::Button::new("Revert tile")).clicked() {
                    revert = true;
                }
            });
            // A drag over the view paints each cell it enters once.
            if let Some(cell) = stroke
                && this.click && this.last_stroke != Some(cell) {
                if this.height.is_none() && !this.remove {
                    this.height = lowest(area, cell, heights).map(|l| l + 1.0);
                }
                wanted = Some((covered(area, cell, Some(this.radius)), this.remove));
            }
            if !this.message.is_empty() {
                ui.label(&this.message);
            }
            ui.checkbox(&mut this.true_look, "Without editor tint (faint from above)");
            ui.small("Water is flat; the ground covers what lies below it. Save with Ctrl+S.");
    })(ui);
    this.last_stroke = stroke;

    let (path, area) = tile?;
    let cells: BTreeMap<usize, CellWater> = if revert {
        this.edits.get(path)?.originals.iter()
            .map(|(&i, chunks)| (i, CellWater::Chunks(chunks.clone()))).collect()
    } else {
        let (indices, remove) = wanted?;
        let style = this.style();
        let height = this.height.unwrap_or(0.0);
        indices.into_iter().map(|i| (i, if remove {
            CellWater::Chunks(Vec::new())
        } else {
            CellWater::Fill { height, style }
        })).collect()
    };
    let count = cells.len();
    let filling = cells.values().any(|c| matches!(c, CellWater::Fill { .. }));
    match this.change(path, area, heights, cells) {
        Ok((after, dry)) => {
            this.message = if revert {
                "Water of this tile is as before.".into()
            } else if filling && dry > 0 {
                format!("{} cells filled, {dry} stay dry (ground above the water).", count - dry)
            } else {
                format!("{count} cells changed.")
            };
            Some(after)
        }
        Err(error) => {
            this.message = error;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wildstar_formats::area::builder::AreaBuilder;

    #[test]
    fn a_change_is_saved_and_reverted() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let path = Path::new("Test.4040.area");
        let mut tool = WaterTool::default();
        let fill = CellWater::Fill { height: 9.0, style: tool.style() };
        // Unsaved terrain edits count: lower one vertex of cell 0.
        let (wet, dry) = tool.change(path, &area, &[(8, 8, 5.0)], BTreeMap::from([(0, fill)])).unwrap();
        assert_eq!(dry, 0);
        assert_eq!(wet.cells[0].as_ref().unwrap().water_style().unwrap().0, 9.0);
        // The terrain itself stays as loaded.
        assert_eq!(wet.cells[0].as_ref().unwrap().height(8, 8), Some(10.0));
        let originals = tool.edits[path].originals.iter()
            .map(|(&i, c)| (i, CellWater::Chunks(c.clone()))).collect();
        let (back, _) = tool.change(path, &wet, &[], originals).unwrap();
        assert_eq!(back.original, area.original);
        // Both belong to the step that is still open.
        tool.end_step();
        tool.end_step();
        assert_eq!((tool.pushes, tool.undo[0].len()), (1, 2));
        assert_eq!(tool.undo[0][0].1[&0], CellWater::Chunks(Vec::new()));
    }

    #[test]
    fn water_keeps_the_textures_painted_since_the_file_was_read() {
        let mut area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        for cell in [0, 5] {
            let slots = area.cells[cell].as_mut().unwrap().blocks[1].as_mut().unwrap();
            slots[..4].copy_from_slice(&120u32.to_le_bytes());
        }
        let path = Path::new("Test.4040.area");
        let mut tool = WaterTool::default();
        let fill = CellWater::Fill { height: 11.0, style: tool.style() };
        let (wet, _) = tool.change(path, &area, &[], BTreeMap::from([(0, fill)])).unwrap();
        assert!(!wet.cells[0].as_ref().unwrap().water_chunks().is_empty());
        for cell in [0, 5] { assert_eq!(wet.cells[cell].as_ref().unwrap().layers().unwrap()[0], 120); }
        // Taking it away again keeps them too.
        let (dry, _) = tool.change(path, &wet, &[], BTreeMap::from([(0, CellWater::Chunks(Vec::new()))])).unwrap();
        for cell in [0, 5] { assert_eq!(dry.cells[cell].as_ref().unwrap().layers().unwrap()[0], 120); }
    }
}
