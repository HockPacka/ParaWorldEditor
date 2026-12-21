//! Writing props back: the `pORP` chunk and the `PORP` id list of every cell.
//! Records that did not change keep their bytes and their cell entries.
use std::collections::{BTreeSet, HashMap, HashSet};

use super::{read_u32, AreaCell, AreaProp, RawArea};

/// A prop as it should be in the file; `position_xyz`, rotation and scale are world values.
#[derive(Debug, Clone)]
pub struct PropRecord {
    pub prop: AreaProp,
    /// World rectangle `[min_x, min_z, max_x, max_z]`, used when the record moved or is new.
    pub bounds: Option<[f32; 4]>,
}

/// Half size of the rectangle of a new or moved prop without known bounds.
const FALLBACK_REACH: f32 = 2.0;

/// Same model at the same place, so the stored record can stay as it is.
pub fn same_prop(a: &AreaProp, b: &AreaProp) -> bool {
    let close = |x: f32, y: f32| (x - y).abs() < 1e-3;
    let dot: f32 = a.rotation_xyzw.iter().zip(b.rotation_xyzw).map(|(x, y)| x * y).sum();
    let length = |q: [f32; 4]| q.iter().map(|v| v * v).sum::<f32>().sqrt();
    let turned = a.rotation_xyzw != b.rotation_xyzw
        && dot.abs() / (length(a.rotation_xyzw) * length(b.rotation_xyzw)).max(1e-6) < 0.999_999;
    a.position_xyz.iter().zip(b.position_xyz).all(|(&x, y)| close(x, y))
        && !turned
        && (a.scale - b.scale).abs() < 1e-4
        && a.model_path == b.model_path
        && a.tint == b.tint
        && a.parent_id() == b.parent_id()
}

fn conjugate(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

fn put(record: &mut [u8; 104], at: usize, bytes: &[u8]) {
    record[at..at + bytes.len()].copy_from_slice(bytes);
}

/// Write `prop` into its record: grouped props are stored relative to the parent.
fn set_transform(record: &mut [u8; 104], prop: &AreaProp, parent: Option<&AreaProp>) {
    let (mut position, mut rotation, mut scale) = (prop.position_xyz, prop.rotation_xyzw, prop.scale);
    if let Some(parent) = parent {
        let turn = super::metadata::unit(parent.rotation_xyzw);
        let back = conjugate(turn);
        let size = if parent.scale.abs() > 1e-6 { parent.scale } else { 1.0 };
        let offset: [f32; 3] = std::array::from_fn(|i| position[i] - parent.position_xyz[i]);
        let turned = super::metadata::multiply(
            super::metadata::multiply(back, [offset[0], offset[1], offset[2], 0.0]),
            turn,
        );
        position = std::array::from_fn(|i| turned[i] / size);
        rotation = super::metadata::multiply(back, super::metadata::unit(rotation));
        scale /= size;
    }
    put(record, 28, &scale.to_le_bytes());
    for (i, value) in rotation.iter().enumerate() {
        put(record, 32 + i * 4, &value.to_le_bytes());
    }
    for (i, value) in position.iter().enumerate() {
        put(record, 48 + i * 4, &value.to_le_bytes());
    }
    put(record, 80, &prop.tint.to_le_bytes());
}

/// Covered cells `x0,z0,x1,z1` in map-wide 32 m cells, end exclusive.
fn cell_rect(position: [f32; 3], bounds: Option<[f32; 4]>) -> [u16; 4] {
    let [x0, z0, x1, z1] = bounds.unwrap_or([
        position[0] - FALLBACK_REACH,
        position[2] - FALLBACK_REACH,
        position[0] + FALLBACK_REACH,
        position[2] + FALLBACK_REACH,
    ]);
    let cell = |v: f32| ((v / 32.0).floor() as i64 + 1024).clamp(0, u16::MAX as i64 - 1) as u16;
    [cell(x0), cell(z0), cell(x1) + 1, cell(z1) + 1]
}

/// First child and next sibling of every record in a group whose members changed.
fn relink(records: &mut [(u32, [u8; 104])], touched: &HashSet<u32>) {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (id, record) in records.iter() {
        let parent = u32::from_le_bytes(record[4..8].try_into().unwrap());
        if parent != 0 {
            children.entry(parent).or_default().push(*id);
        }
    }
    let mut links: HashMap<u32, (Option<u32>, Option<u32>)> = HashMap::new();
    for &parent in touched {
        let list = children.get(&parent).cloned().unwrap_or_default();
        links.entry(parent).or_default().0 = Some(list.first().copied().unwrap_or(0));
        for (n, &child) in list.iter().enumerate() {
            links.entry(child).or_default().1 = Some(list.get(n + 1).copied().unwrap_or(0));
        }
    }
    for (id, record) in records.iter_mut() {
        let Some(&(first, next)) = links.get(id) else { continue };
        if let Some(first) = first {
            put(record, 8, &first.to_le_bytes());
        }
        if let Some(next) = next {
            put(record, 12, &next.to_le_bytes());
        }
    }
}

fn id_list(cell: &AreaCell) -> Vec<u32> {
    cell.subchunks.iter().filter(|c| &c.id == b"PORP")
        .flat_map(|c| c.data.chunks_exact(4).map(|v| u32::from_le_bytes(v.try_into().unwrap())))
        .collect()
}

/// The decoded cell bytes with `ids` as its prop list.
fn with_id_list(decoded: &[u8], cell: &AreaCell, ids: &[u32]) -> Vec<u8> {
    let start = cell.subchunks.first().map_or(decoded.len(), |c| c.file_offset);
    let mut out = decoded[..start].to_vec();
    let push = |out: &mut Vec<u8>, id: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(id);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
    };
    let list: Vec<u8> = ids.iter().flat_map(|id| id.to_le_bytes()).collect();
    // The prop list is the first sub chunk of a cell in client files.
    if !list.is_empty() {
        push(&mut out, b"PORP", &list);
    }
    for chunk in cell.subchunks.iter().filter(|c| &c.id != b"PORP") {
        push(&mut out, &chunk.id, &chunk.data);
    }
    out
}

impl RawArea {
    /// A new AREA byte stream holding exactly `records`. `origin` is the tile's first
    /// cell in map-wide 32 m cells. Returns the original bytes when nothing changed.
    pub fn with_props(&self, records: &[PropRecord], origin: [i32; 2]) -> Result<Vec<u8>, String> {
        let old = self.prop_placements()?;
        let old_by_id: HashMap<u32, &AreaProp> = old.iter().map(|p| (p.id(), p)).collect();
        let by_id: HashMap<u32, &AreaProp> = records.iter().map(|r| (r.prop.id(), &r.prop)).collect();
        if by_id.len() != records.len() || by_id.contains_key(&0) {
            return Err("AREA: prop ids have to be unique and not 0".into());
        }
        let changed: HashSet<u32> = records.iter()
            .filter(|r| old_by_id.get(&r.prop.id()).is_none_or(|o| !same_prop(o, &r.prop)))
            .map(|r| r.prop.id())
            .collect();
        let removed: HashSet<u32> =
            old_by_id.keys().filter(|id| !by_id.contains_key(id)).copied().collect();
        if changed.is_empty() && removed.is_empty() {
            return Ok(self.original.clone());
        }
        if self.compressed {
            return Err("AREA: props of compressed (_Low) files cannot be written".into());
        }

        // Records: unchanged ones keep their bytes.
        let mut out: Vec<(u32, [u8; 104])> = Vec::with_capacity(records.len());
        let mut names: HashMap<u32, Option<&str>> = HashMap::new();
        let mut rects: HashMap<u32, [u16; 4]> = HashMap::new();
        let mut touched_parents = HashSet::new();
        for entry in records {
            let prop = &entry.prop;
            let id = prop.id();
            let mut record = prop.raw_record;
            if changed.contains(&id) {
                let parent = by_id.get(&prop.parent_id()).copied().filter(|_| prop.parent_id() != 0);
                set_transform(&mut record, prop, parent);
                let rect = cell_rect(prop.position_xyz, entry.bounds);
                for (i, value) in rect.iter().enumerate() {
                    put(&mut record, 60 + i * 2, &value.to_le_bytes());
                }
                rects.insert(id, rect);
                if !old_by_id.contains_key(&id) && prop.parent_id() != 0 {
                    touched_parents.insert(prop.parent_id());
                    touched_parents.insert(id);
                }
            } else if let Some(original) = old_by_id.get(&id) {
                record = original.raw_record;
            }
            names.insert(id, prop.model_path.as_deref());
            out.push((id, record));
        }
        touched_parents.extend(removed.iter()
            .filter_map(|id| old_by_id.get(id).map(|p| p.parent_id()))
            .filter(|&id| id != 0));
        relink(&mut out, &touched_parents);
        out.sort_by_key(|r| r.0);

        // Chunk: count, records, then the data area. The loaded data area is copied
        // unchanged, so its offsets only move with the number of records; names and
        // blocks of records from elsewhere are appended.
        let old_chunk = self.chunks.iter().find(|c| &c.id == b"pORP").map(|c| c.data.as_slice());
        let old_table = 4 + old.len() * 104;
        let table = 4 + out.len() * 104;
        let mut data = old_chunk.and_then(|c| c.get(old_table..)).unwrap_or_default().to_vec();
        let moved = |offset: u32| (offset as usize - old_table + table) as u32;
        let mut offsets: HashMap<String, u32> = old.iter()
            .filter(|p| p.name_offset != 0)
            .filter_map(|p| Some((p.model_path.clone()?, moved(p.name_offset))))
            .collect();
        let mut porp = (out.len() as u32).to_le_bytes().to_vec();
        for (id, mut record) in out.clone() {
            let original = old_by_id.get(&id);
            let name = match names[&id] {
                Some(name) => {
                    let kept = original.filter(|o| o.model_path.as_deref() == Some(name) && o.name_offset != 0);
                    match kept {
                        Some(o) => moved(o.name_offset),
                        None => *offsets.entry(name.to_owned()).or_insert_with(|| {
                            let at = (table + data.len()) as u32;
                            data.extend(name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
                            at
                        }),
                    }
                }
                None => 0,
            };
            let block = match original {
                Some(o) if !o.extra.is_empty() => moved(u32::from_le_bytes(o.raw_record[24..28].try_into().unwrap())),
                Some(o) => u32::from_le_bytes(o.raw_record[24..28].try_into().unwrap()),
                None => {
                    let extra = &by_id[&id].extra;
                    if extra.is_empty() {
                        0
                    } else {
                        let at = (table + data.len()) as u32;
                        data.extend_from_slice(extra);
                        at
                    }
                }
            };
            put(&mut record, 20, &name.to_le_bytes());
            put(&mut record, 24, &block.to_le_bytes());
            porp.extend_from_slice(&record);
        }
        porp.extend(data);

        // Cell lists.
        let mut lists: HashMap<usize, Vec<u32>> = HashMap::new();
        let mut listed = HashSet::new();
        for cell in self.cells.iter().flatten() {
            let before = id_list(cell);
            let (x, z) = (origin[0] + (cell.index % 16) as i32, origin[1] + (cell.index / 16) as i32);
            let mut ids: BTreeSet<u32> = before.iter().copied()
                .filter(|id| !removed.contains(id) && !rects.contains_key(id))
                .collect();
            for (&id, &[x0, z0, x1, z1]) in &rects {
                if (x0 as i32..x1 as i32).contains(&x) && (z0 as i32..z1 as i32).contains(&z) {
                    ids.insert(id);
                }
            }
            listed.extend(ids.iter().copied());
            let ids: Vec<u32> = ids.into_iter().collect();
            if ids != before {
                lists.insert(cell.index, ids);
            }
        }
        if let Some(id) = rects.keys().find(|id| !listed.contains(id)) {
            let name = names[id].unwrap_or("group");
            return Err(format!("AREA: prop {name} lies outside every cell of this tile"));
        }

        let output = self.assemble_props(&porp, &lists)?;
        let verify = Self::from_bytes(output.clone())?;
        let read = verify.prop_placements()?;
        if read.len() != records.len() || verify.cell_count() != self.cell_count() {
            return Err("AREA: prop verification failed (count)".into());
        }
        for prop in &read {
            let wanted = by_id[&prop.id()];
            let off = (0..3).any(|i| (prop.position_xyz[i] - wanted.position_xyz[i]).abs() > 0.05);
            if off || prop.model_path != wanted.model_path || prop.extra != wanted.extra {
                return Err(format!("AREA: prop verification failed (record {})", prop.id()));
            }
        }
        for (before, after) in self.cells.iter().zip(&verify.cells) {
            if let (Some(a), Some(b)) = (before, after)
                && (a.flags != b.flags || a.blocks != b.blocks)
            {
                return Err("AREA: prop writing changed terrain data".into());
            }
        }
        Ok(output)
    }

    fn assemble_props(&self, porp: &[u8], lists: &HashMap<usize, Vec<u32>>) -> Result<Vec<u8>, String> {
        let is_cells = |id: &[u8; 4]| id == b"KNHC" || id == b"CHNK";
        let has_props = self.chunks.iter().any(|c| &c.id == b"pORP");
        let mut output = self.original.get(..8).ok_or("AREA: no file header")?.to_vec();
        let push = |output: &mut Vec<u8>, id: &[u8; 4], data: &[u8]| -> Result<(), String> {
            output.extend_from_slice(id);
            let size = u32::try_from(data.len()).map_err(|_| "AREA: chunk size overflow")?;
            output.extend_from_slice(&size.to_le_bytes());
            output.extend_from_slice(data);
            Ok(())
        };
        for chunk in &self.chunks {
            if &chunk.id == b"pORP" {
                push(&mut output, b"pORP", porp)?;
                continue;
            }
            if !is_cells(&chunk.id) {
                push(&mut output, &chunk.id, &chunk.data)?;
                continue;
            }
            let input = chunk.data.as_slice();
            let mut rebuilt = Vec::with_capacity(input.len());
            let (mut pos, mut last) = (0usize, 0usize);
            while pos < input.len() {
                let word = read_u32(input, pos)?;
                let delta = (word >> 24) as usize;
                let len = (word & 0x00ff_ffff) as usize;
                let data = input.get(pos + 4..pos + 4 + len).ok_or("AREA: truncated cell")?;
                let index = last + delta;
                last = index + 1;
                match lists.get(&index).zip(self.cells.get(index).and_then(Option::as_ref)) {
                    Some((ids, cell)) => {
                        let data = with_id_list(data, cell, ids);
                        if data.len() > 0x00ff_ffff {
                            return Err("AREA: cell grew too large".into());
                        }
                        rebuilt.extend_from_slice(&((delta as u32) << 24 | data.len() as u32).to_le_bytes());
                        rebuilt.extend_from_slice(&data);
                    }
                    None => rebuilt.extend_from_slice(&input[pos..pos + 4 + len]),
                }
                pos += 4 + len;
            }
            push(&mut output, &chunk.id, &rebuilt)?;
            if !has_props {
                push(&mut output, b"pORP", porp)?;
            }
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area::builder::AreaBuilder;

    fn prop(id: u32, parent: u32, at: [f32; 3], name: Option<&str>) -> PropRecord {
        let mut raw_record = [0; 104];
        put(&mut raw_record, 0, &id.to_le_bytes());
        put(&mut raw_record, 4, &parent.to_le_bytes());
        PropRecord {
            prop: AreaProp {
                index: 0, model_path: name.map(str::to_owned), scale: 2.0,
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0], position_xyz: at, tint: 0xFF7F_7F7F,
                name_offset: 0, raw_record, extra: Vec::new(),
            },
            bounds: None,
        }
    }

    #[test]
    fn props_are_added_moved_and_removed() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let origin = [1024, 1024];
        assert_eq!(area.with_props(&[], origin).unwrap(), area.original);

        let mut group = prop(5, 0, [40.0, 10.0, 40.0], None);
        group.prop.extra = [1u32, 5, 0, 210].iter().flat_map(|v| v.to_le_bytes()).collect();
        let child = prop(6, 5, [42.0, 10.0, 40.0], Some("Art/Prop/a.m3"));
        let saved = RawArea::from_bytes(area.with_props(&[group.clone(), child.clone()], origin).unwrap())
            .unwrap();
        let read = saved.prop_placements().unwrap();
        assert_eq!(read.len(), 2);
        assert_eq!(read[1].position_xyz, child.prop.position_xyz);
        assert_eq!(read[1].model_path, child.prop.model_path);
        assert_eq!(read[0].extra, group.prop.extra, "data block kept");
        assert_eq!(read[0].raw_record[8..12], 6u32.to_le_bytes(), "first child linked");
        assert_eq!(id_list(saved.cells[17].as_ref().unwrap()), [5, 6]);

        // Saving what was just read changes nothing.
        let same: Vec<_> = read.iter().map(|p| PropRecord { prop: p.clone(), bounds: None }).collect();
        assert_eq!(saved.with_props(&same, origin).unwrap(), saved.original);

        let mut moved = same.clone();
        for entry in &mut moved {
            entry.prop.position_xyz[0] += 64.0;
        }
        let after = RawArea::from_bytes(saved.with_props(&moved, origin).unwrap()).unwrap();
        assert!(id_list(after.cells[17].as_ref().unwrap()).is_empty());
        assert_eq!(id_list(after.cells[19].as_ref().unwrap()), [5, 6]);

        let gone = RawArea::from_bytes(after.with_props(&[], origin).unwrap()).unwrap();
        assert!(gone.prop_placements().unwrap().is_empty());
        assert!(gone.cells.iter().flatten().all(|c| id_list(c).is_empty()));
    }

    /// `cargo test -p wildstar_formats real_props -- --ignored`, with `WildStar/` present.
    #[test]
    #[ignore]
    fn real_props_survive_a_move_and_back() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        let (cache, _) = crate::archive::mount(&root.join("WildStar/Patch/ClientData")).unwrap();
        for (file, origin) in [("Eastern.3747.area", [1136, 880]), ("Eastern.3647.area", [1136, 864])] {
            let area = RawArea::from_path(&cache.join("Map/Eastern").join(file)).unwrap();
            let props = area.prop_placements().unwrap();
            let records = |props: &[AreaProp]| -> Vec<PropRecord> {
                props.iter().map(|p| PropRecord { prop: p.clone(), bounds: None }).collect()
            };
            assert_eq!(area.with_props(&records(&props), origin).unwrap(), area.original, "{file}");
            // Move one grouped or free prop and delete another.
            let mut edited = props.clone();
            edited[0].position_xyz[1] += 3.0;
            edited.remove(1);
            let saved = area.with_props(&records(&edited), origin).unwrap();
            let saved = RawArea::from_bytes(saved).unwrap();
            let read = saved.prop_placements().unwrap();
            assert_eq!(read.len(), props.len() - 1);
            // Every data block is still where its record says.
            let blocks = |list: &[AreaProp]| -> HashMap<u32, Vec<u8>> {
                list.iter().filter(|p| !p.extra.is_empty()).map(|p| (p.id(), p.extra.clone())).collect()
            };
            assert!(!blocks(&edited).is_empty());
            assert_eq!(blocks(&read), blocks(&edited), "{file}");
            println!("{file}: {} -> {} bytes", area.original.len(), saved.original.len());
        }
    }
}
