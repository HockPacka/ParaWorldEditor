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
    /// Ids and weights of single corners, in the order (0, 0), (1, 0), (0, 1), (1, 1).
    /// They go over `sky`; a cell without skies gives its other corners the same.
    pub corners: [Option<Corner>; 4],
}

/// The four WorldSky ids of a cell corner and their weights, 255 in all.
pub type Corner = ([u32; 4], [u8; 4]);

/// `share` (0 to 1) of `sky` over what a corner shows now; the three strongest others stay.
pub fn mixed(now: Option<Corner>, sky: u32, share: f32) -> Corner {
    let mut parts: Vec<(u32, f32)> = now.into_iter().flat_map(|(ids, weights)| ids.into_iter().zip(weights))
        .filter(|&(id, weight)| id != 0 && weight > 0 && id != sky).map(|(id, weight)| (id, f32::from(weight))).collect();
    let own = now.into_iter().flat_map(|(ids, weights)| ids.into_iter().zip(weights))
        .filter(|p| p.0 == sky).map(|p| f32::from(p.1)).sum::<f32>();
    parts.sort_by(|a, b| b.1.total_cmp(&a.1));
    parts.truncate(3);
    let all = own + parts.iter().map(|p| p.1).sum::<f32>();
    let share = if all > 0.0 { share.clamp(0.0, 1.0) } else { 1.0 };
    let mut out = ([0; 4], [0; 4]);
    let mut left = 255u8;
    for (slot, (id, weight)) in parts.into_iter().rev().enumerate() {
        let weight = ((weight / all * (1.0 - share) * 255.0).round() as u8).min(left);
        if weight == 0 { continue; }
        (out.0[slot], out.1[slot]) = (id, weight);
        left -= weight;
    }
    // Retail cells list the main id in the last slot.
    if left > 0 { (out.0[3], out.1[3]) = (sky, left); }
    out
}

/// Several corners over each other, each with its share: the four strongest skies of all.
pub fn blended(parts: &[(Corner, f32)]) -> Option<Corner> {
    let mut all: Vec<(u32, f32)> = Vec::new();
    for ((ids, weights), share) in parts {
        for (&id, &weight) in ids.iter().zip(weights) {
            let part = f32::from(weight) * share;
            if id == 0 || part <= 0.0 { continue; }
            match all.iter_mut().find(|a| a.0 == id) { Some(found) => found.1 += part, None => all.push((id, part)) }
        }
    }
    all.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    all.truncate(4);
    let total: f32 = all.iter().map(|a| a.1).sum();
    let main = all.first()?.0;
    let mut out = ([0; 4], [0; 4]);
    let mut left = 255u8;
    for (slot, (id, part)) in all.into_iter().skip(1).rev().enumerate() {
        let weight = ((part / total * 255.0).round() as u8).min(left);
        if weight == 0 { continue; }
        (out.0[slot], out.1[slot]) = (id, weight);
        left -= weight;
    }
    (out.0[3], out.1[3]) = (main, left);
    Some(out)
}

/// Whether two corners show the same, whatever the order of their slots.
pub fn same_sky(a: &Corner, b: &Corner) -> bool {
    let share = |c: &Corner, id: u32| c.0.iter().zip(c.1).filter(|p| *p.0 == id).map(|p| i32::from(p.1)).sum::<i32>();
    a.0.iter().chain(&b.0).filter(|&&id| id != 0).all(|&id| (share(a, id) - share(b, id)).abs() <= 1)
}

/// Sky (ids, weights) and zone (selector, ids) blocks of a cell as they are, to
/// put them back exactly. `None` outside leaves them, inside takes the block away.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ZoneSkyBlocks {
    pub sky: Option<[Option<Vec<u8>>; 2]>,
    pub zone: Option<[Option<Vec<u8>>; 2]>,
}

impl super::AreaCell {
    pub fn zone_sky_blocks(&self, sky: bool, zone: bool) -> ZoneSkyBlocks {
        let pair = |bits: [usize; 2]| bits.map(|bit| self.blocks[bit].clone());
        ZoneSkyBlocks { sky: sky.then(|| pair([6, 7])), zone: zone.then(|| pair([16, 28])) }
    }
}

impl CellAssign {
    pub fn sets_sky(&self) -> bool { self.sky.is_some() || self.corners.iter().any(Option::is_some) }

    /// `newer` wins where it sets a value.
    pub fn merge(&mut self, newer: CellAssign) {
        self.zone = newer.zone.or(self.zone);
        if newer.sky.is_some() { (self.sky, self.corners) = (newer.sky, [None; 4]); }
        for (mine, new) in self.corners.iter_mut().zip(newer.corners) { *mine = new.or(*mine); }
    }
}

fn quad(id: u32) -> Vec<u8> {
    [id, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect()
}

impl RawArea {
    /// The file with `changes` (cell index to assignment) applied. Everything
    /// else is kept byte for byte.
    pub fn with_zone_sky(&self, changes: &BTreeMap<usize, CellAssign>) -> Result<Vec<u8>, String> {
        self.with_cells(changes, &|cell, assign| assign_cell(cell, *assign))
    }

    /// The file with these blocks put back.
    pub fn with_zone_sky_blocks(&self, changes: &BTreeMap<usize, ZoneSkyBlocks>) -> Result<Vec<u8>, String> {
        self.with_cells(changes, &|cell, blocks| {
            let (mut now, tail) = split(cell)?;
            for (bits, pair) in [([6, 7], &blocks.sky), ([16, 28], &blocks.zone)] {
                let Some(pair) = pair else { continue };
                for (bit, data) in bits.into_iter().zip(pair) {
                    if data.as_ref().is_some_and(|d| d.len() != BLOCK_SIZES[bit]) { return Err("AREA: block of the wrong size".into()); }
                    now[bit] = data.clone();
                }
            }
            let flags = now.iter().enumerate().fold(0u32, |f, (bit, b)| if b.is_some() { f | 1 << bit } else { f });
            let mut out = flags.to_le_bytes().to_vec();
            now.iter().flatten().for_each(|b| out.extend_from_slice(b));
            out.extend_from_slice(tail);
            Ok(out)
        })
    }

    fn with_cells<T>(&self, changes: &BTreeMap<usize, T>, change: &dyn Fn(&[u8], &T) -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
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
                let cell = change(cell, assign)?;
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

type Blocks = [Option<Vec<u8>>; 32];

/// The blocks of a stored cell and what follows them.
fn split(cell: &[u8]) -> Result<(Blocks, &[u8]), String> {
    let head = cell.get(..4).ok_or("AREA: cell without flags")?;
    let flags = u32::from_le_bytes(head.try_into().unwrap());
    let mut blocks: Blocks = std::array::from_fn(|_| None);
    let mut pos = 4;
    for (bit, size) in BLOCK_SIZES.iter().enumerate() {
        if flags & (1 << bit) != 0 {
            blocks[bit] = Some(cell.get(pos..pos + size).ok_or("AREA: block truncated")?.to_vec());
            pos += size;
        }
    }
    Ok((blocks, &cell[pos..]))
}

fn assign_cell(cell: &[u8], assign: CellAssign) -> Result<Vec<u8>, String> {
    let head = cell.get(..4).ok_or("AREA: cell without flags")?;
    let mut flags = u32::from_le_bytes(head.try_into().unwrap());
    let (mut blocks, tail) = split(cell)?;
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
    if let Some(first) = assign.corners.iter().flatten().next() {
        let bytes = |corner: &Corner| corner.0.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        let mut ids = blocks[6].clone().unwrap_or_else(|| bytes(first).repeat(4));
        let mut weights = blocks[7].clone().unwrap_or_else(|| first.1.repeat(4));
        for (i, corner) in assign.corners.iter().enumerate() {
            let Some(corner) = corner else { continue };
            ids[i * 16..i * 16 + 16].copy_from_slice(&bytes(corner));
            weights[i * 4..i * 4 + 4].copy_from_slice(&corner.1);
        }
        (blocks[6], blocks[7]) = (Some(ids), Some(weights));
        flags |= 1 << 6 | 1 << 7;
    }
    let mut set = |bit: usize, data: Vec<u8>| {
        blocks[bit] = Some(data);
        flags |= 1 << bit;
    };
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
        let changes = BTreeMap::from([(17, CellAssign { zone: Some(1414), sky: Some(216), ..Default::default() })]);
        let after = RawArea::from_bytes(area.with_zone_sky(&changes).unwrap()).unwrap();
        let cell = after.cells[17].as_ref().unwrap();
        assert_eq!(cell.zones(), Some([1414, 0, 0, 0]));
        assert_eq!(cell.sky_ids().unwrap()[3], [0, 0, 0, 216]);
        assert_eq!(cell.sky_weights().unwrap()[0], [0, 0, 0, 255]);
        assert_eq!(cell.height(3, 3), area.cells[17].as_ref().unwrap().height(3, 3));
        assert_eq!(after.cells[18].as_ref().unwrap().blocks, area.cells[18].as_ref().unwrap().blocks);
        // One corner half of another sky; the rest stays.
        let corner = mixed(Some(([0, 0, 0, 216], [0, 0, 0, 255])), 9, 0.5);
        assert_eq!(corner.1.iter().map(|&w| u32::from(w)).sum::<u32>(), 255);
        let soft = BTreeMap::from([(17, CellAssign { corners: [None, Some(corner), None, None], ..Default::default() }),
            (18, CellAssign { corners: [Some(corner), None, None, None], ..Default::default() })]);
        let soft = RawArea::from_bytes(after.with_zone_sky(&soft).unwrap()).unwrap();
        let cell = soft.cells[17].as_ref().unwrap();
        assert_eq!((cell.sky_ids().unwrap()[0], cell.sky_ids().unwrap()[1]), ([0, 0, 0, 216], [216, 0, 0, 9]));
        assert_eq!(cell.zones(), Some([1414, 0, 0, 0]));
        assert_eq!(soft.cells[18].as_ref().unwrap().sky_weights().unwrap(), [corner.1; 4], "no corner is left without a sky");
        assert_eq!(mixed(None, 9, 0.1), ([0, 0, 0, 9], [0, 0, 0, 255]));
        assert_eq!(mixed(Some(corner), 9, 1.0), ([0, 0, 0, 9], [0, 0, 0, 255]));
        assert_eq!(mixed(Some(corner), 9, 0.0), corner);
        // Applying the same again changes nothing.
        assert_eq!(after.with_zone_sky(&changes).unwrap(), after.original);
        // The old blocks put back give the old file, also where there were none.
        let old = [17, 18].map(|i| (i, area.cells[i].as_ref().unwrap().zone_sky_blocks(true, true)));
        assert_eq!(soft.with_zone_sky_blocks(&BTreeMap::from(old)).unwrap(), area.original);
        // Half of two corners, and the order of slots does not matter.
        let (a, b) = (([0, 0, 0, 5], [0, 0, 0, 255]), ([5, 0, 0, 9], [55, 0, 0, 200]));
        let both = blended(&[(a, 0.5), (b, 0.5)]).unwrap();
        assert_eq!((both.0[3], both.1.iter().map(|&w| u32::from(w)).sum::<u32>()), (5, 255));
        assert!(same_sky(&b, &([9, 5, 0, 0], [200, 55, 0, 0])) && !same_sky(&a, &b));
        assert!(blended(&[]).is_none());
    }
}
