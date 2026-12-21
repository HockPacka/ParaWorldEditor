//! `.dgn` dungeon definitions (`NGND` v6) and their dressing files; see docs/i3_dgn_format.md.
use crate::binary::{f32_at as f32_le, u32_at as u32_le, u64_at as u64_le};

const DEF_HEADER: usize = 0x50;
const DRESSING_HEADER: usize = 0x30;
const PLACEMENT: usize = 0x80;

#[derive(Debug, Clone)]
pub struct Definition {
    /// Virtual path of the `.i3` structure.
    pub model: String,
    /// Virtual paths of the numbered dressing files, in source order.
    pub dressings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Placement {
    pub model: String,
    pub scale: f32,
    pub position: [f32; 3],
    pub rotation_xyzw: [f32; 4],
}

fn u32_at(data: &[u8], at: usize) -> Result<u32, String> {
    u32_le(data, at).ok_or_else(|| "DGN: truncated".to_string())
}
fn offset_at(data: &[u8], at: usize) -> Result<usize, String> {
    u64_le(data, at)
        .and_then(|v| usize::try_from(v).ok())
        .filter(|&v| v <= data.len())
        .ok_or_else(|| "DGN: offset out of bounds".to_string())
}
fn utf16(data: &[u8], at: usize, count: usize) -> Result<String, String> {
    let bytes = count.checked_mul(2)
        .and_then(|len| at.checked_add(len).and_then(|end| data.get(at..end)))
        .ok_or("DGN: string out of bounds")?;
    let units: Vec<u16> = bytes.chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .take_while(|&c| c != 0)
        .collect();
    Ok(String::from_utf16_lossy(&units))
}

pub fn read_definition(data: &[u8]) -> Result<Definition, String> {
    if data.get(..4) != Some(b"NGND") || u32_at(data, 4)? != 6 {
        return Err("DGN: not an NGND v6 definition".into());
    }
    let string = |at: usize| -> Result<String, String> {
        utf16(data, DEF_HEADER + offset_at(data, at + 8)?, u32_at(data, at)? as usize)
    };
    let model = string(0x28)?;
    let count = u32_at(data, 0x38)? as usize;
    if count > 4096 {
        return Err("DGN: implausible dressing count".into());
    }
    let list = DEF_HEADER + offset_at(data, 0x40)?;
    // Nested strings are relative to the 16-byte aligned end of the dressing array.
    let pool = (list + count * 0x28 + 15) & !15;
    let mut dressings = Vec::with_capacity(count);
    for i in 0..count {
        let entry = list + i * 0x28;
        let length = u32_at(data, entry + 0x18)? as usize;
        dressings.push(utf16(data, pool + offset_at(data, entry + 0x20)?, length)?);
    }
    Ok(Definition { model, dressings })
}

pub fn read_dressing(data: &[u8]) -> Result<Vec<Placement>, String> {
    let count = u32_at(data, 0x08)? as usize;
    let pool = count.checked_mul(PLACEMENT)
        .and_then(|len| len.checked_add(DRESSING_HEADER))
        .filter(|&end| end <= data.len())
        .ok_or("DGN: placements out of bounds")?;
    let float = |at: usize| f32_le(data, at).ok_or_else(|| "DGN: truncated".to_string());
    (0..count).map(|i| {
        let record = DRESSING_HEADER + i * PLACEMENT;
        let name = utf16(data, pool + offset_at(data, record + 0x10)?, u32_at(data, record + 8)? as usize)?;
        Ok(Placement {
            model: name,
            scale: float(record + 0x30)?,
            position: [float(record + 0x40)?, float(record + 0x44)?, float(record + 0x48)?],
            rotation_xyzw: [float(record + 0x50)?, float(record + 0x54)?,
                float(record + 0x58)?, float(record + 0x5c)?],
        })
    }).collect()
}
