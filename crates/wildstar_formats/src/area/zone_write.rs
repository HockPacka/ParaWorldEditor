//! Assigning a WorldZone and a WorldSky to terrain cells.
//!
//! Zone: block 28 holds four zone ids, bits 3..4 of block 16 pick one per
//! sample. Sky: block 6 holds four ids for each of the four cell corners,
//! block 7 their weights. A cell without these blocks gets them added.
use std::collections::BTreeMap;

use super::{BLOCK_SIZES, RawArea};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellAssign {
    /// WorldZone id for the whole cell.
    pub zone: Option<u32>,
    /// WorldSky id for all four corners.
    pub sky: Option<u32>,
}

impl CellAssign {
    /// `newer` wins where it sets a value.
    pub fn merge(&mut self, newer: CellAssign) {
        self.zone = newer.zone.or(self.zone);
        self.sky = newer.sky.or(self.sky);
    }
}

fn quad(id: u32) -> Vec<u8> {
    [id, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect()
}

impl RawArea {
    /// The file with `changes` (cell index to assignment) applied. Everything
    /// else is kept byte for byte.
    pub fn with_zone_sky(&self, changes: &BTreeMap<usize, CellAssign>) -> Result<Vec<u8>, String> {
        if self.compressed {
            return Err("Zones and sky of _Low tiles cannot be edited".into());
        }
        let mut output = self.original.get(..8).ok_or("AREA: no file header")?.to_vec();
        let mut done = 0;
        for chunk in &self.chunks {
            output.extend_from_slice(&chunk.id);
            if &chunk.id != b"KNHC" && &chunk.id != b"CHNK" {
                output.extend_from_slice(&(chunk.data.len() as u32).to_le_bytes());
                output.extend_from_slice(&chunk.data);
                continue;
            }
            let input = chunk.data.as_slice();
            let mut rebuilt = Vec::with_capacity(input.len());
            let (mut pos, mut next) = (0, 0);
            while pos < input.len() {
                let word = input.get(pos..pos + 4).ok_or("AREA: cell header truncated")?;
                let word = u32::from_le_bytes(word.try_into().unwrap());
                let delta = word >> 24;
                let len = (word & 0x00ff_ffff) as usize;
                let cell = input.get(pos + 4..pos + 4 + len).ok_or("AREA: cell truncated")?;
                pos += 4 + len;
                let index = next + delta as usize;
                next = index + 1;
                let Some(assign) = changes.get(&index) else {
                    rebuilt.extend_from_slice(&word.to_le_bytes());
                    rebuilt.extend_from_slice(cell);
                    continue;
                };
                let cell = assign_cell(cell, *assign)?;
                let len = u32::try_from(cell.len()).ok().filter(|&n| n <= 0x00ff_ffff)
                    .ok_or("AREA: cell too large")?;
                rebuilt.extend_from_slice(&((delta << 24) | len).to_le_bytes());
                rebuilt.extend_from_slice(&cell);
                done += 1;
            }
            output.extend_from_slice(&(rebuilt.len() as u32).to_le_bytes());
            output.extend_from_slice(&rebuilt);
        }
        if done != changes.len() {
            return Err("AREA: an edited cell is not in the file".into());
        }
        Ok(output)
    }
}

fn assign_cell(cell: &[u8], assign: CellAssign) -> Result<Vec<u8>, String> {
    let head = cell.get(..4).ok_or("AREA: cell without flags")?;
    let mut flags = u32::from_le_bytes(head.try_into().unwrap());
    let mut blocks: [Option<Vec<u8>>; 32] = std::array::from_fn(|_| None);
    let mut pos = 4;
    for (bit, size) in BLOCK_SIZES.iter().enumerate() {
        if flags & (1 << bit) != 0 {
            blocks[bit] = Some(cell.get(pos..pos + size).ok_or("AREA: block truncated")?.to_vec());
            pos += size;
        }
    }
    let tail = &cell[pos..];
    let needs_selector = assign.zone.is_some() && blocks[16].is_none();
    let mut set = |bit: usize, data: Vec<u8>| {
        debug_assert_eq!(data.len(), BLOCK_SIZES[bit]);
        blocks[bit] = Some(data);
        flags |= 1 << bit;
    };
    if let Some(sky) = assign.sky {
        // Retail cells list the id in the last slot and give it all the weight.
        let corner: Vec<u8> = [0, 0, 0, sky].iter().flat_map(|v| v.to_le_bytes()).collect();
        set(6, corner.repeat(4));
        set(7, [0, 0, 0, 255].repeat(4));
    }
    if let Some(zone) = assign.zone {
        set(28, quad(zone));
    }
    if needs_selector {
        // The selector picks the zone slot per sample; a cell without one gets "slot 0".
        set(16, vec![0; BLOCK_SIZES[16]]);
    }
    if assign.zone.is_some() && let Some(selector) = blocks[16].as_mut() {
        selector.iter_mut().for_each(|v| *v &= !0x18);
    }
    let mut out = flags.to_le_bytes().to_vec();
    blocks.iter().flatten().for_each(|b| out.extend_from_slice(b));
    out.extend_from_slice(tail);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area::builder::AreaBuilder;

    #[test]
    fn zone_and_sky_are_added_and_nothing_else_changes() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let changes = BTreeMap::from([(17, CellAssign { zone: Some(1414), sky: Some(216) })]);
        let after = RawArea::from_bytes(area.with_zone_sky(&changes).unwrap()).unwrap();
        let cell = after.cells[17].as_ref().unwrap();
        assert_eq!(cell.zones(), Some([1414, 0, 0, 0]));
        assert_eq!(cell.sky_ids().unwrap()[3], [0, 0, 0, 216]);
        assert_eq!(cell.sky_weights().unwrap()[0], [0, 0, 0, 255]);
        assert_eq!(cell.height(3, 3), area.cells[17].as_ref().unwrap().height(3, 3));
        assert_eq!(after.cells[18].as_ref().unwrap().blocks, area.cells[18].as_ref().unwrap().blocks);
        // Applying the same again changes nothing.
        assert_eq!(after.with_zone_sky(&changes).unwrap(), after.original);
    }
}
