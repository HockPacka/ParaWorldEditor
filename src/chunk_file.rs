//! Saved pieces of the map: one `.chunk` file each, holding ground, textures,
//! colours, holes, road and clutter marks, objects with their records, water,
//! zones and skies. Files of the first version end after the objects.
//! The files can be copied between machines and pasted on any map.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use wildstar_formats::area::AreaProp;
use wildstar_formats::area::water_write::Surface;

use crate::area_tool::{Copied, Object};
use crate::slice_view::Look;

const MAGIC: &[u8] = b"PWCHUNK2";
const FIRST: &[u8] = b"PWCHUNK1";
/// The second version, packed.
const PACKED: &[u8] = b"PWCHUNKZ";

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

/// In order, so that neighbours lie together and the file packs well.
fn sorted<V>(all: &std::collections::HashMap<(i32, i32), V>) -> Vec<(&(i32, i32), &V)> {
    let mut list: Vec<_> = all.iter().collect();
    list.sort_unstable_by_key(|e| *e.0);
    list
}

fn pack(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut out = flate2::write::ZlibEncoder::new(PACKED.to_vec(), flate2::Compression::default());
    out.write_all(bytes).and_then(|()| out.finish()).map_err(|e| e.to_string())
}

pub fn encode(c: &Copied) -> Vec<u8> {
    let mut w = Writer(MAGIC.to_vec());
    w.f32(c.clip.centre.x);
    w.f32(c.clip.centre.y);
    w.f32(c.clip.level);
    w.u32(c.clip.points.len() as u32);
    for (&(x, z), &(rise, weight)) in sorted(&c.clip.points) {
        w.i32(x); w.i32(z); w.f32(rise); w.f32(weight);
    }
    w.u32(c.textures.len() as u32);
    for (&(x, z), layers) in sorted(&c.textures) {
        w.i32(x); w.i32(z);
        for &(id, share) in layers { w.u32(id); w.0.push((share * 255.0).round() as u8); }
    }
    w.u32(c.colors.len() as u32);
    for (&(x, z), rgba) in sorted(&c.colors) {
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
    w.u32(c.water.len() as u32);
    for Surface { header, indices, vertices } in &c.water {
        w.0.extend(header);
        w.u32(indices.len() as u32);
        for &i in indices { w.u32(i); }
        w.bytes(vertices);
    }
    w.u32(c.zones.len() as u32);
    for (&(x, z), ids) in &c.zones {
        w.i32(x); w.i32(z);
        // Mostly one zone for all sixteen texels.
        let one = ids.iter().all(|id| *id == ids[0]);
        w.0.push(one as u8);
        for &id in &ids[..if one { 1 } else { 16 }] { w.u32(id); }
    }
    w.u32(c.sky.len() as u32);
    for (&(x, z), corners) in &c.sky {
        w.i32(x); w.i32(z); w.u32(corners.len() as u32);
        for (ids, weights) in corners {
            for &id in ids { w.u32(id); }
            w.0.extend(weights);
        }
    }
    w.0
}

pub fn decode(bytes: &[u8]) -> Option<Copied> {
    if let Some(packed) = bytes.strip_prefix(PACKED) {
        use std::io::Read;
        let mut plain = Vec::new();
        // The largest piece takes about 300 MB.
        flate2::read::ZlibDecoder::new(packed).take(1 << 30).read_to_end(&mut plain).ok()?;
        return if plain.starts_with(PACKED) { None } else { decode(&plain) };
    }
    let first = bytes.strip_prefix(FIRST);
    let mut r = Reader(first.or_else(|| bytes.strip_prefix(MAGIC))?);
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
    if first.is_some() { return Some(c); }
    for _ in 0..r.count()? {
        let header = r.array()?;
        let count = r.count()?;
        let indices = (0..count).map(|_| r.u32()).collect::<Option<Vec<u32>>>()?;
        let vertices = r.bytes()?;
        if vertices.len() % 72 != 0 || indices.len() % 3 != 0 || indices.iter().any(|&i| i as usize >= vertices.len() / 72) { return None; }
        c.water.push(Surface { header, indices, vertices });
    }
    for _ in 0..r.count()? {
        let key = r.key()?;
        let ids = if r.u8()? == 1 { [r.u32()?; 16] } else {
            let mut ids = [0; 16];
            for id in &mut ids { *id = r.u32()?; }
            ids
        };
        c.zones.insert(key, ids);
    }
    for _ in 0..r.count()? {
        let key = r.key()?;
        let mut corners = Vec::new();
        for _ in 0..r.count()? { corners.push(([r.u32()?, r.u32()?, r.u32()?, r.u32()?], r.array()?)); }
        c.sky.insert(key, corners);
    }
    Some(c)
}

/// Save a copy under a name, in a folder of the library if one is given.
/// Returns the name it got there.
pub fn keep(folder: &str, name: &str, copied: &Copied, look: Option<&Look>) -> Result<String, String> {
    let path = inside(folder)?.join(file_name(name));
    save(&path, copied, look)?;
    Ok(title(&path))
}

/// A folder of the library; an empty name is the library itself.
fn inside(name: &str) -> Result<PathBuf, String> {
    let root = folder().ok_or("No settings folder")?;
    let safe: String = name.trim().chars().map(|c| if c.is_alphanumeric() || " -_()".contains(c) { c } else { '_' }).collect();
    Ok(if safe.is_empty() { root } else { root.join(safe) })
}

/// Name of the folder a chunk lies in, empty for none.
pub fn folder_of(path: &Path) -> String {
    let parent = path.parent();
    if parent == folder().as_deref() || parent.is_some() && parent == crate::parts::folder().map(|f| f.join("Chunks")).as_deref() { return String::new(); }
    parent.and_then(|p| p.file_name()).map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// `folder/name` of a chunk.
fn title(path: &Path) -> String {
    let (folder, name) = (folder_of(path), path.file_stem().unwrap_or_default().to_string_lossy());
    if folder.is_empty() { name.into_owned() } else { format!("{folder}/{name}") }
}

pub fn move_to(path: &Path, folder: &str) -> Result<String, String> {
    let to = inside(folder)?.join(path.file_name().ok_or("no file name")?);
    if to.exists() { return Err("there is a chunk of that name already".into()); }
    if let Some(parent) = to.parent() { std::fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
    let favourite = favourites().contains(&title(path));
    std::fs::rename(path, &to).map_err(|e| e.to_string())?;
    if favourite { set_favourite(path, false); set_favourite(&to, true); }
    Ok(title(&to))
}

/// Whether a chunk belongs to the user, not to the parts folder.
pub fn is_own(path: &Path) -> bool { folder().is_some_and(|root| path.starts_with(root)) }

/// Give a chunk of the library another name, folder or both.
pub fn rename(path: &Path, name: Option<&str>, to_folder: Option<&str>) -> Result<String, String> {
    if !is_own(path) { return Err("It belongs to the parts folder and stays there".into()); }
    let folder = match to_folder { Some(f) => inside(f)?, None => path.parent().ok_or("no folder")?.to_owned() };
    let file = match name { Some(n) => file_name(n), None => path.file_name().ok_or("no file name")?.to_string_lossy().into_owned() };
    let to = folder.join(file);
    if to == path { return Ok(title(path)); }
    if to.exists() { return Err(format!("There is a chunk {} already", title(&to))); }
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let favourite = favourites().contains(&title(path));
    std::fs::rename(path, &to).map_err(|e| e.to_string())?;
    if favourite { set_favourite(path, false); set_favourite(&to, true); }
    Ok(title(&to))
}

/// Take a chunk out of the library; its file goes to a folder beside it.
pub fn take_out(path: &Path) -> Result<PathBuf, String> {
    if !is_own(path) { return Err("It belongs to the parts folder and stays there".into()); }
    let away = folder().and_then(|f| Some(f.parent()?.join("chunks_removed"))).ok_or("No settings folder")?;
    std::fs::create_dir_all(&away).map_err(|e| e.to_string())?;
    let base = title(path).replace('/', " - ");
    let to = (0..).map(|n| away.join(if n == 0 { format!("{base}.chunk") } else { format!("{base} ({n}).chunk") })).find(|p| !p.exists()).unwrap();
    std::fs::rename(path, &to).map_err(|e| e.to_string())?;
    set_favourite(path, false);
    Ok(to)
}

fn favourites() -> BTreeSet<String> {
    folder().and_then(|f| std::fs::read_to_string(f.join("favourites.txt")).ok())
        .map(|text| text.lines().map(str::to_owned).collect()).unwrap_or_default()
}

pub fn set_favourite(path: &Path, on: bool) {
    let mut all = favourites();
    let changed = if on { all.insert(title(path)) } else { all.remove(&title(path)) };
    if changed && let Some(folder) = folder() {
        let _ = std::fs::write(folder.join("favourites.txt"), all.into_iter().collect::<Vec<_>>().join("\n"));
    }
}

pub fn save(path: &Path, copied: &Copied, look: Option<&Look>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Its description and picture follow at the end, so that the library need not read all of it.
    let mut bytes = pack(&encode(copied))?;
    let mut tail = Writer::default();
    tail.bytes(about(copied).as_bytes());
    tail.bytes(&picture(copied, look, PICTURE));
    bytes.extend(&tail.0);
    bytes.extend((tail.0.len() as u32).to_le_bytes());
    bytes.extend(TAIL);
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

/// Description and picture from the end of a file.
fn tail(path: &Path) -> Option<(String, Vec<u8>)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let mut end = [0; 12];
    file.seek(SeekFrom::End(-12)).ok()?;
    file.read_exact(&mut end).ok()?;
    let length = u32::from_le_bytes(end[..4].try_into().ok()?);
    if end[4..] != *TAIL || length as usize > PICTURE * PICTURE * 4 + 4096 { return None; }
    file.seek(SeekFrom::End(-12 - i64::from(length))).ok()?;
    let mut bytes = vec![0; length as usize];
    file.read_exact(&mut bytes).ok()?;
    let mut r = Reader(&bytes);
    let info = String::from_utf8(r.bytes()?).ok()?;
    let picture = r.bytes()?;
    (picture.len() == PICTURE * PICTURE * 4).then_some((info, picture))
}

/// Size and contents in a few words.
pub fn about(c: &Copied) -> String {
    let size = crate::area_ops::bounds(c.clip.points.keys()).map_or((0, 0), |(a, b)| ((b.0 - a.0) * 2, (b.1 - a.1) * 2));
    format!("{} x {} m, {} object(s){}", size.0, size.1, c.objects.len(), if c.water.is_empty() { "" } else { ", water" })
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
    /// Folder in the library, empty for none.
    pub folder: String,
    pub favourite: bool,
    pub picture: Vec<u8>,
    pub side: usize,
    pub texture: Option<bevy_egui::egui::TextureHandle>,
}

impl Entry {
    /// Whether all words are in its name, folder or description.
    pub fn matches(&self, words: &str) -> bool {
        let text = format!("{} {} {}", self.name, self.folder, self.info).to_lowercase();
        words.split_whitespace().all(|w| text.contains(&w.to_lowercase()))
    }
}

const PICTURE: usize = 96;
/// Ends a file that has its description and picture.
const TAIL: &[u8; 8] = b"PWCHTAIL";

/// Shaded relief of the piece in its colours, clear where it has no ground.
pub fn picture(c: &Copied, look: Option<&Look>, side: usize) -> Vec<u8> {
    let mut out = vec![0; side * side * 4];
    let Some((low, high)) = crate::area_ops::bounds(c.clip.points.keys()) else { return out };
    let span = (high.0 - low.0).max(high.1 - low.1).max(1) as f32;
    let (least, most) = c.clip.points.values()
        .fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
    let step = span / side as f32;
    let height = |x: i32, z: i32| c.clip.points.get(&(low.0 + x, low.1 + z)).map(|p| p.0);
    let at = |x: f32, z: f32| {
        let (ix, iz, fx, fz) = (x.floor() as i32, z.floor() as i32, x.fract(), z.fract());
        let first = height(ix, iz)?;
        let h = |x: i32, z: i32| height(x, z).unwrap_or(first);
        Some((first * (1.0 - fx) + h(ix + 1, iz) * fx) * (1.0 - fz) + (h(ix, iz + 1) * (1.0 - fx) + h(ix + 1, iz + 1) * fx) * fz)
    };
    for pz in 0..side {
        for px in 0..side {
            let (x, z) = (px as f32 * step, pz as f32 * step);
            let Some(h) = at(x, z) else { continue };
            let light = at(x - 1.0, z - 1.0).map_or(0.0, |n| ((h - n) / 2.0).clamp(-1.0, 1.0));
            let high = (h - least) / (most - least).max(1.0);
            let grey = (100.0 + high * 90.0 + light * 60.0).clamp(30.0, 250.0) as u8;
            let i = (pz * side + px) * 4;
            let offset = Vec2::new(low.0 as f32 + x, low.1 as f32 + z) * 2.0;
            let colour = look.and_then(|l| l.colour(offset)).map_or([grey, grey, grey.saturating_sub(20)],
                |c| c.map(|v| (f32::from(v) * (1.0 + light * 0.6)).clamp(0.0, 255.0) as u8));
            out[i..i + 3].copy_from_slice(&colour);
            out[i + 3] = 255;
        }
    }
    out
}

fn files() -> Vec<PathBuf> {
    let mut files = folder().map(|root| crate::parts::below(&root, "chunk")).unwrap_or_default();
    files.extend(crate::parts::files("Chunks", "chunk"));
    files
}

type End = (String, Vec<u8>);

/// Description and picture of a file, read again only when it changed.
fn known(path: &Path) -> Option<End> {
    static READ: std::sync::Mutex<BTreeMap<PathBuf, (std::time::SystemTime, u64, End)>> = std::sync::Mutex::new(BTreeMap::new());
    let about_file = std::fs::metadata(path).ok()?;
    let (when, size) = (about_file.modified().ok()?, about_file.len());
    if let Some((_, _, end)) = READ.lock().ok()?.get(path).filter(|k| (k.0, k.1) == (when, size)) { return Some(end.clone()); }
    let end = tail(path).or_else(|| load(path).ok().map(|c| (about(&c), picture(&c, None, PICTURE))))?;
    READ.lock().ok()?.insert(path.to_owned(), (when, size, end.clone()));
    Some(end)
}

/// Read the library before anyone asks for it.
pub fn warm() { std::thread::spawn(|| drop(library())); }

/// Every chunk of the library and of the parts folder, by folder and name.
pub fn library() -> Vec<Entry> {
    let files = files();
    // Hundreds of files take seconds the first time.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let ends: Vec<(PathBuf, (String, Vec<u8>))> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..files.len().div_ceil(20).min(8)).map(|_| scope.spawn(|| {
            let mut mine = Vec::new();
            while let Some(path) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                if let Some(end) = known(path) { mine.push((path.clone(), end)); }
            }
            mine
        })).collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    });
    let favourites = favourites();
    let mut found: Vec<Entry> = ends.into_iter().filter_map(|(path, (info, picture))| {
        Some(Entry { name: path.file_stem()?.to_string_lossy().into_owned(), folder: folder_of(&path),
            favourite: favourites.contains(&title(&path)), info, picture, side: PICTURE, path, texture: None })
    }).collect();
    found.sort_by_key(|e| (e.folder.to_lowercase(), e.name.to_lowercase()));
    found
}

/// The chunk called `name` or `folder/name`.
pub fn find(name: &str) -> Option<PathBuf> {
    let mut files = files();
    files.sort_by_cached_key(|p| title(p).to_lowercase());
    // The full name first: many folders have a piece of the same name.
    files.iter().find(|p| title(p).eq_ignore_ascii_case(name))
        .or_else(|| files.iter().find(|p| p.file_stem().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)))).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Works in the settings folder: run it alone with LOCALAPPDATA and
    /// PARAWORLD_TEST_LIBRARY set to the same empty folder.
    #[test]
    #[ignore]
    fn favourites_follow_a_chunk_to_its_folder() {
        let test = std::env::var("PARAWORLD_TEST_LIBRARY").expect("needs a folder of its own");
        assert_eq!(std::env::var("LOCALAPPDATA").unwrap(), test);
        assert!(library().is_empty(), "the folder is not empty");
        let mut c = Copied::default();
        c.clip.points.insert((0, 0), (1.0, 1.0));
        let root = folder().unwrap();
        save(&root.join("Cliff.chunk"), &c, None).unwrap();
        set_favourite(&find("cliff").unwrap(), true);
        assert!(library()[0].favourite);

        assert_eq!(rename(&find("Cliff").unwrap(), Some("Wall"), Some("Other")).unwrap(), "Other/Wall");
        assert!(library()[0].favourite);
        save(&root.join("Second.chunk"), &c, None).unwrap();
        assert!(rename(&find("Second").unwrap(), Some("Wall"), Some("Other")).is_err(), "never over another one");
        let away = take_out(&find("Second").unwrap()).unwrap();
        assert!(away.is_file() && !away.starts_with(&root) && find("Second").is_none());
        assert_eq!(rename(&find("Other/Wall").unwrap(), Some("Cliff"), Some("")).unwrap(), "Cliff");

        assert_eq!(move_to(&find("Cliff").unwrap(), "Rocks").unwrap(), "Rocks/Cliff");
        let all = library();
        assert_eq!((all.len(), all[0].folder.as_str(), all[0].favourite), (1, "Rocks", true));
        assert_eq!(favourites().len(), 1);
        // One of the same name is not overwritten.
        save(&root.join("Cliff.chunk"), &c, None).unwrap();
        assert!(move_to(&root.join("Cliff.chunk"), "Rocks").is_err());
        assert!(root.join("Cliff.chunk").exists());
        assert_eq!(move_to(&find("Rocks/Cliff").unwrap(), " ").ok(), None);
        std::fs::remove_file(root.join("Cliff.chunk")).unwrap();
        assert_eq!(move_to(&find("Rocks/Cliff").unwrap(), "").unwrap(), "Cliff");
        assert!(library()[0].favourite && library()[0].folder.is_empty());
    }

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
        // A file of the first version is the same up to here.
        let mut old = encode(&c);
        old.truncate(old.len() - 12);
        old[..8].copy_from_slice(FIRST);
        let old = decode(&old).unwrap();
        assert_eq!((old.objects.len(), old.clip.points.len(), old.water.len()), (1, 1, 0));

        c.water.push(Surface { header: [3; 80], indices: vec![0, 1, 2], vertices: vec![5; 216] });
        c.zones.insert((1, -2), [77; 16]);
        c.sky.insert((0, 16), vec![([0, 0, 4, 9], [0, 0, 55, 200])]);
        let bytes = encode(&c);
        let back = decode(&bytes).unwrap();
        assert_eq!(encode(&back), bytes);
        assert_eq!(back.clip.points, c.clip.points);
        assert_eq!(back.objects[0].prop.model_path, c.objects[0].prop.model_path);
        assert_eq!((&back.water, &back.zones, &back.sky), (&c.water, &c.zones, &c.sky));
        assert!(decode(&bytes[..bytes.len() - 1]).is_none());
        // What the library reads from the end of a file leaves the rest as it was.
        let path = std::env::temp_dir().join(format!("paraworld-chunk-test-{}.chunk", std::process::id()));
        save(&path, &c, None).unwrap();
        let (info, picture) = tail(&path).unwrap();
        assert_eq!((info.as_str(), picture.len()), ("0 x 0 m, 1 object(s), water", PICTURE * PICTURE * 4));
        assert_eq!(encode(&load(&path).unwrap()), bytes);
        let kept = std::fs::read(&path).unwrap();
        assert!(kept.starts_with(PACKED) && decode(&pack(&pack(&bytes).unwrap()).unwrap()).is_none());
        std::fs::write(&path, &bytes).unwrap();
        assert!(tail(&path).is_none() && load(&path).is_ok());
        std::fs::remove_file(&path).unwrap();
        let entry = Entry { name: "Red cliff".into(), folder: "Rocks".into(), info, picture, side: PICTURE, favourite: false, path, texture: None };
        assert!(entry.matches("rock CLIFF") && entry.matches("water") && !entry.matches("cliff blue"));
        assert_eq!(file_name(" My hill: 1/2 "), "My hill_ 1_2.chunk");
    }
}
