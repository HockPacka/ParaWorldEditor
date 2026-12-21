//! Saved pieces of the map: one `.chunk` file each, holding ground, textures,
//! colours, holes, road and clutter marks and the objects with their records.
//! The files can be copied between machines and pasted on any map.
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use wildstar_formats::area::AreaProp;

use crate::area_tool::{Copied, Object};

const MAGIC: &[u8] = b"PWCHUNK1";

pub fn folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("ParaWorldEditor").join("chunks"))
}

/// A file name that is safe on any system.
pub fn file_name(name: &str) -> String {
    let safe: String = name.trim().chars()
        .map(|c| if c.is_alphanumeric() || " -_()".contains(c) { c } else { '_' }).collect();
    format!("{}.chunk", if safe.is_empty() { "chunk" } else { &safe })
}

#[derive(Default)]
struct Writer(Vec<u8>);
impl Writer {
    fn u32(&mut self, v: u32) { self.0.extend(v.to_le_bytes()); }
    fn i32(&mut self, v: i32) { self.0.extend(v.to_le_bytes()); }
    fn f32(&mut self, v: f32) { self.0.extend(v.to_le_bytes()); }
    fn bytes(&mut self, v: &[u8]) { self.u32(v.len() as u32); self.0.extend(v); }
}

struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if n > self.0.len() { return None; }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Some(head)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> { self.take(N)?.try_into().ok() }
    fn u8(&mut self) -> Option<u8> { Some(self.array::<1>()?[0]) }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.array()?)) }
    fn i32(&mut self) -> Option<i32> { Some(i32::from_le_bytes(self.array()?)) }
    fn f32(&mut self) -> Option<f32> { Some(f32::from_le_bytes(self.array()?)) }
    fn key(&mut self) -> Option<(i32, i32)> { Some((self.i32()?, self.i32()?)) }
    fn bytes(&mut self) -> Option<Vec<u8>> { let n = self.u32()? as usize; Some(self.take(n)?.to_vec()) }
    /// A count that the rest of the file can still hold.
    fn count(&mut self) -> Option<usize> { let n = self.u32()? as usize; (n <= self.0.len()).then_some(n) }
}

pub fn encode(c: &Copied) -> Vec<u8> {
    let mut w = Writer(MAGIC.to_vec());
    w.f32(c.clip.centre.x);
    w.f32(c.clip.centre.y);
    w.f32(c.clip.level);
    w.u32(c.clip.points.len() as u32);
    for (&(x, z), &(rise, weight)) in &c.clip.points {
        w.i32(x); w.i32(z); w.f32(rise); w.f32(weight);
    }
    w.u32(c.textures.len() as u32);
    for (&(x, z), layers) in &c.textures {
        w.i32(x); w.i32(z);
        for &(id, share) in layers { w.u32(id); w.0.push((share * 255.0).round() as u8); }
    }
    w.u32(c.colors.len() as u32);
    for (&(x, z), rgba) in &c.colors {
        w.i32(x); w.i32(z); w.0.extend(rgba);
    }
    w.u32(c.holes.len() as u32);
    for &(x, z) in &c.holes { w.i32(x); w.i32(z); }
    w.u32(c.marks.len() as u32);
    for (&(x, z), &bits) in &c.marks { w.i32(x); w.i32(z); w.0.push(bits); }
    w.u32(c.objects.len() as u32);
    for Object { prop, above } in &c.objects {
        w.u32(prop.index as u32);
        w.f32(*above);
        w.f32(prop.scale);
        for v in prop.rotation_xyzw { w.f32(v); }
        for v in prop.position_xyz { w.f32(v); }
        w.u32(prop.tint);
        w.u32(prop.name_offset);
        w.0.extend(prop.raw_record);
        w.bytes(&prop.extra);
        w.bytes(prop.model_path.as_deref().unwrap_or("").as_bytes());
    }
    w.0
}

pub fn decode(bytes: &[u8]) -> Option<Copied> {
    let mut r = Reader(bytes.strip_prefix(MAGIC)?);
    let mut c = Copied::default();
    c.clip.centre = Vec2::new(r.f32()?, r.f32()?);
    c.clip.level = r.f32()?;
    for _ in 0..r.count()? { c.clip.points.insert(r.key()?, (r.f32()?, r.f32()?)); }
    for _ in 0..r.count()? {
        let key = r.key()?;
        let mut layers = [(0, 0.0); 4];
        for slot in &mut layers { *slot = (r.u32()?, r.u8()? as f32 / 255.0); }
        c.textures.insert(key, layers);
    }
    for _ in 0..r.count()? { c.colors.insert(r.key()?, r.array()?); }
    for _ in 0..r.count()? { c.holes.insert(r.key()?); }
    for _ in 0..r.count()? { c.marks.insert(r.key()?, r.u8()?); }
    for _ in 0..r.count()? {
        let index = r.u32()? as usize;
        let above = r.f32()?;
        let scale = r.f32()?;
        let rotation_xyzw = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
        let position_xyz = [r.f32()?, r.f32()?, r.f32()?];
        let tint = r.u32()?;
        let name_offset = r.u32()?;
        let raw_record = r.array::<104>()?;
        let extra = r.bytes()?;
        let path = String::from_utf8(r.bytes()?).ok()?;
        c.objects.push(Object { above, prop: AreaProp { index, model_path: (!path.is_empty()).then_some(path),
            scale, rotation_xyzw, position_xyz, tint, name_offset, raw_record, extra } });
    }
    Some(c)
}

pub fn save(path: &Path, copied: &Copied) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, encode(copied)).map_err(|e| e.to_string())
}

pub fn load(path: &Path) -> Result<Copied, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    decode(&bytes).ok_or_else(|| "Not a chunk file of this version.".into())
}

/// A piece in the library with its picture seen from above.
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub info: String,
    pub picture: Vec<u8>,
    pub texture: Option<bevy_egui::egui::TextureHandle>,
}

pub const PICTURE: usize = 48;

/// Grey shaded relief of the piece, clear where it has no ground.
fn picture(c: &Copied) -> Vec<u8> {
    let mut out = vec![0; PICTURE * PICTURE * 4];
    let Some((low, high)) = crate::area_ops::bounds(c.clip.points.keys()) else { return out };
    let span = (high.0 - low.0).max(high.1 - low.1).max(1) as f32;
    let (least, most) = c.clip.points.values()
        .fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
    let step = span / PICTURE as f32;
    let at = |x: f32, z: f32| c.clip.points.get(&((low.0 as f32 + x).round() as i32,
        (low.1 as f32 + z).round() as i32)).map(|p| p.0);
    for pz in 0..PICTURE {
        for px in 0..PICTURE {
            let (x, z) = (px as f32 * step, pz as f32 * step);
            let Some(h) = at(x, z) else { continue };
            let light = at(x - step, z - step).map_or(0.0, |n| ((h - n) / (step * 2.0)).clamp(-1.0, 1.0));
            let high = (h - least) / (most - least).max(1.0);
            let grey = (100.0 + high * 90.0 + light * 60.0).clamp(30.0, 250.0) as u8;
            let i = (pz * PICTURE + px) * 4;
            out[i..i + 4].copy_from_slice(&[grey, grey, grey.saturating_sub(20), 255]);
        }
    }
    out
}

/// Every chunk in the folder, by name.
pub fn library() -> Vec<Entry> {
    let Some(entries) = folder().and_then(|f| std::fs::read_dir(f).ok()) else { return Vec::new() };
    let mut found: Vec<Entry> = entries.flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "chunk"))
        .filter_map(|path| {
            let c = load(&path).ok()?;
            let size = crate::area_ops::bounds(c.clip.points.keys())
                .map_or((0, 0), |(a, b)| ((b.0 - a.0) * 2, (b.1 - a.1) * 2));
            Some(Entry { name: path.file_stem()?.to_string_lossy().into_owned(), picture: picture(&c),
                info: format!("{} x {} m, {} object(s)", size.0, size.1, c.objects.len()),
                path, texture: None })
        }).collect();
    found.sort_by_key(|e| e.name.to_lowercase());
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chunk_survives_its_file() {
        let mut c = Copied::default();
        c.clip.centre = Vec2::new(64.0, -32.0);
        c.clip.level = -970.5;
        c.clip.points.insert((1, -2), (3.5, 1.0));
        c.textures.insert((0, 1), [(7, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)]);
        c.colors.insert((2, 2), [1, 2, 3, 4]);
        c.holes.insert((1, -2));
        c.marks.insert((5, 5), 0x20);
        c.objects.push(Object { above: 1.5, prop: AreaProp { index: 4, model_path: Some("Art\\Tree.m3".into()),
            scale: 2.0, rotation_xyzw: [0.0, 0.0, 0.0, 1.0], position_xyz: [1.0, 2.0, 3.0], tint: 9,
            name_offset: 0, raw_record: [7; 104], extra: vec![1, 2, 3] } });
        let bytes = encode(&c);
        let back = decode(&bytes).unwrap();
        assert_eq!(encode(&back), bytes);
        assert_eq!(back.clip.points, c.clip.points);
        assert_eq!(back.objects[0].prop.model_path, c.objects[0].prop.model_path);
        assert!(decode(&bytes[..bytes.len() - 1]).is_none());
        assert_eq!(file_name(" My hill: 1/2 "), "My hill_ 1_2.chunk");
    }
}
