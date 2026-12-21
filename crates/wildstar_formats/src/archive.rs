//! Read-only access to the client's `.index` / `.archive` pairs.
//!
//! Readers work on ordinary paths, so a mounted archive has a cache folder into
//! which a file is extracted the first time it is asked for ([`ensure`]).
//! Map areas appear there as empty placeholders, so they can be listed and picked.
//!
//! The `.index` / `.archive` layout (KCAP, XDIA and CRAA blocks) is the one described by
//! Halon (Narthorn, GPL v3) and the NexusVault template `WS_ARCHIVE.bt` (AGPL v3).
//! The code is written independently.
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs::{self, File};
use std::hash::Hasher;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy)]
struct Entry {
    compression: u32,
    size: u64,
    sha1: [u8; 20],
}

/// Header and block table shared by index and archive files.
struct Pack {
    file: File,
    table: Vec<(u64, u64)>,
    root: usize,
}
fn u32_at(data: &[u8], at: usize) -> Result<u32, String> {
    data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
        .ok_or_else(|| "PACK: truncated".into())
}
fn u64_at(data: &[u8], at: usize) -> Result<u64, String> {
    data.get(at..at + 8).map(|b| u64::from_le_bytes(b.try_into().expect("8 bytes")))
        .ok_or_else(|| "PACK: truncated".into())
}
impl Pack {
    fn open(path: &Path) -> Result<Self, String> {
        let fail = |e: std::io::Error| format!("{}: {e}", path.display());
        let mut file = File::open(path).map_err(fail)?;
        let mut header = [0u8; 556];
        file.read_exact(&mut header).map_err(fail)?;
        if &header[..4] != b"KCAP" {
            return Err(format!("{} is not a PACK file", path.display()));
        }
        let (table_at, count, root) = (u64_at(&header, 536)?, u32_at(&header, 544)?, u32_at(&header, 552)?);
        if count > 4_000_000 {
            return Err("PACK: implausible block count".into());
        }
        let mut raw = vec![0; count as usize * 16];
        file.seek(SeekFrom::Start(table_at)).map_err(fail)?;
        file.read_exact(&mut raw).map_err(fail)?;
        let table = raw.chunks_exact(16)
            .map(|e| (u64::from_le_bytes(e[..8].try_into().expect("8")), u64::from_le_bytes(e[8..].try_into().expect("8"))))
            .collect();
        Ok(Self { file, table, root: root as usize })
    }

    fn block(&mut self, index: usize) -> Result<Vec<u8>, String> {
        let &(offset, size) = self.table.get(index).ok_or("PACK: block out of range")?;
        if size > 1 << 30 {
            return Err("PACK: implausible block size".into());
        }
        let mut data = vec![0; size as usize];
        self.file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        self.file.read_exact(&mut data).map_err(|e| e.to_string())?;
        Ok(data)
    }
}

/// `path` (with `/`, original case) and content of every file named by the index.
fn read_index(index: &mut Pack) -> Result<Vec<(String, Entry)>, String> {
    let root = index.block(index.root)?;
    if root.get(..4) != Some(b"XDIA") {
        return Err("index: unexpected root block".into());
    }
    let mut files = Vec::new();
    let mut pending = vec![(String::new(), u32_at(&root, 12)? as usize)];
    let mut folders = 0usize;
    while let Some((prefix, block)) = pending.pop() {
        folders += 1;
        if folders > 1_000_000 {
            return Err("index: folder loop".into());
        }
        let data = index.block(block)?;
        let (dirs, count) = (u32_at(&data, 0)? as usize, u32_at(&data, 4)? as usize);
        let entries = 8 + dirs * 8;
        let names = data.get(entries + count * 56..).ok_or("index: truncated folder")?;
        let name = |at: u32| -> Result<String, String> {
            let rest = names.get(at as usize..).ok_or("index: bad name")?;
            let end = rest.iter().position(|&b| b == 0).ok_or("index: bad name")?;
            let name = String::from_utf8_lossy(&rest[..end]).into_owned();
            // Names become paths on disk.
            if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':']) {
                return Err(format!("index: unsafe name {name:?}"));
            }
            Ok(name)
        };
        for i in 0..dirs {
            let at = 8 + i * 8;
            pending.push((format!("{prefix}{}/", name(u32_at(&data, at)?)?), u32_at(&data, at + 4)? as usize));
        }
        for i in 0..count {
            let at = entries + i * 56;
            let sha1 = data[at + 32..at + 52].try_into().expect("20 bytes");
            let entry = Entry { compression: u32_at(&data, at + 4)?, size: u64_at(&data, at + 16)?, sha1 };
            files.push((format!("{prefix}{}", name(u32_at(&data, at)?)?), entry));
        }
    }
    Ok(files)
}

fn decompress(compression: u32, data: Vec<u8>, size: u64) -> Result<Vec<u8>, String> {
    let size = usize::try_from(size).map_err(|_| "file too large")?;
    let out = match compression {
        1 => data,
        3 => {
            let mut out = Vec::with_capacity(size);
            flate2::read::DeflateDecoder::new(&data[..]).take(size as u64 + 1)
                .read_to_end(&mut out).map_err(|e| format!("deflate: {e}"))?;
            out
        }
        5 => {
            // Five property bytes, then the raw stream; the size is in the index.
            let options = lzma_rs::decompress::Options {
                unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(Some(size as u64)),
                ..Default::default()
            };
            let mut out = Vec::with_capacity(size);
            lzma_rs::lzma_decompress_with_options(&mut &data[..], &mut out, &options)
                .map_err(|e| format!("lzma: {e}"))?;
            out
        }
        other => return Err(format!("unknown compression {other}")),
    };
    if out.len() != size {
        return Err(format!("size mismatch: got {}, expected {size}", out.len()));
    }
    Ok(out)
}

struct Mount {
    cache: PathBuf,
    /// The game folder: loose files there override the archive.
    loose: PathBuf,
    archive: Mutex<Pack>,
    /// SHA-1 -> block of the archive.
    blocks: HashMap<[u8; 20], usize>,
    /// Lowercase `dir/file` -> content.
    entries: HashMap<String, Entry>,
}
static MOUNTS: Mutex<Vec<Arc<Mount>>> = Mutex::new(Vec::new());

/// Open `<base>.index` / `<base>.archive`. Returns the cache folder of this
/// content and the relative paths of all files in it.
pub fn mount(base: &Path) -> Result<(PathBuf, Vec<String>), String> {
    let index_path = base.with_extension("index");
    let bytes = fs::read(&index_path).map_err(|e| format!("{}: {e}", index_path.display()))?;
    let mut hash = DefaultHasher::new();
    hash.write(&bytes);
    let name = base.file_name().ok_or("archive without a name")?;
    let cache = std::env::temp_dir().join("paraworld-archive-cache")
        .join(format!("{:016x}", hash.finish())).join(name);
    mount_into(base, cache)
}

fn mount_into(base: &Path, cache: PathBuf) -> Result<(PathBuf, Vec<String>), String> {
    let files = read_index(&mut Pack::open(&base.with_extension("index"))?)?;
    let mut archive = Pack::open(&base.with_extension("archive"))?;
    let root = archive.block(archive.root)?;
    if root.get(..4) != Some(b"CRAA") {
        return Err("archive: unexpected root block".into());
    }
    let (count, table) = (u32_at(&root, 8)? as usize, u32_at(&root, 12)? as usize);
    let listed = archive.block(table)?;
    if listed.len() < count * 32 {
        return Err("archive: truncated block table".into());
    }
    let blocks = listed.chunks_exact(32).take(count)
        .map(|e| (e[4..24].try_into().expect("20 bytes"),
            u32::from_le_bytes(e[..4].try_into().expect("4 bytes")) as usize))
        .collect();
    fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let mut names = Vec::with_capacity(files.len());
    let mut entries = HashMap::with_capacity(files.len());
    for (name, entry) in files {
        let lower = name.to_lowercase();
        // Placeholders so file dialogs and map discovery see the areas.
        if lower.starts_with("map/") && lower.ends_with(".area") {
            let path = cache.join(&name);
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::OpenOptions::new().write(true).create_new(true).open(&path);
        }
        entries.insert(lower, entry);
        names.push(name);
    }
    let loose = base.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default();
    // Loose map tiles the archive does not know also need a placeholder.
    for name in loose_files(&loose.join("Map")) {
        if name.extension().is_some_and(|e| e.eq_ignore_ascii_case("area")) {
            let path = cache.join("Map").join(name);
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::OpenOptions::new().write(true).create_new(true).open(&path);
        }
    }
    let mounted = Arc::new(Mount { cache: cache.clone(), loose, archive: Mutex::new(archive), blocks, entries });
    let mut mounts = MOUNTS.lock().map_err(|_| "archive lock")?;
    mounts.retain(|m| m.cache != cache);
    mounts.push(mounted);
    Ok((cache, names))
}

/// Read a tile for a map index without populating the disk cache with every AREA.
pub fn read_for_index(path: &Path) -> Result<Vec<u8>, String> {
    let found = MOUNTS.lock().map_err(|_| "archive lock")?.iter()
        .find_map(|m| path.strip_prefix(&m.cache).ok().map(|rel| (m.clone(), rel.to_owned())));
    let read = |file: &Path| fs::read(file).map_err(|e| format!("{}: {e}", file.display()));
    let Some((mount, relative)) = found else { return read(path) };
    let loose = mount.loose.join(&relative);
    if loose.is_file() { return read(&loose); }
    let key = relative.to_string_lossy().replace('\\', "/").to_lowercase();
    let Some(entry) = mount.entries.get(&key) else { return read(path) };
    let &block = mount.blocks.get(&entry.sha1).ok_or_else(|| format!("{key}: not in archive"))?;
    let data = mount.archive.lock().map_err(|_| "archive lock")?.block(block)?;
    decompress(entry.compression, data, entry.size)
}

/// Extract `path` if it belongs to a mounted archive and is not on disk yet.
/// Any other path is left alone.
pub fn ensure(path: &Path) -> Result<(), String> {
    let found = {
        let mounts = MOUNTS.lock().map_err(|_| "archive lock")?;
        mounts.iter().find_map(|m| path.strip_prefix(&m.cache).ok().map(|rest| (m.clone(), rest.to_path_buf())))
    };
    let Some((mount, relative)) = found else { return Ok(()) };
    if overlay(path, &mount.loose.join(&relative))? {
        return Ok(());
    }
    let key = relative.to_string_lossy().replace('\\', "/").to_lowercase();
    let Some(entry) = mount.entries.get(&key) else { return Ok(()) };
    if fs::metadata(path).is_ok_and(|m| m.len() == entry.size) {
        return Ok(());
    }
    let &block = mount.blocks.get(&entry.sha1).ok_or_else(|| format!("{key}: not in the archive"))?;
    let data = mount.archive.lock().map_err(|_| "archive lock")?.block(block)?;
    let data = decompress(entry.compression, data, entry.size).map_err(|e| format!("{key}: {e}"))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let partial = partial_path(path);
    fs::write(&partial, data).map_err(|e| format!("{key}: {e}"))?;
    fs::rename(&partial, path).map_err(|e| format!("{key}: {e}"))
}

/// Written first and renamed, so other threads never see a half written file.
fn partial_path(path: &Path) -> PathBuf {
    path.with_extension(format!("part{:?}", std::thread::current().id()).replace(['(', ')'], ""))
}

/// Files below `folder`, relative to it.
pub fn loose_files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => pending.push(entry.path()),
                Ok(kind) if kind.is_file() => {
                    found.extend(entry.path().strip_prefix(folder).ok().map(Path::to_path_buf));
                }
                _ => {}
            }
        }
    }
    found
}

/// Put the loose file over the cached one. When the loose file is gone, the
/// copy is thrown away so the archive content returns.
fn overlay(cached: &Path, loose: &Path) -> Result<bool, String> {
    let mut marker = cached.as_os_str().to_owned();
    marker.push(".loose");
    let marker = PathBuf::from(marker);
    if loose.is_file() {
        if let Some(parent) = cached.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let partial = partial_path(cached);
        fs::copy(loose, &partial).map_err(|e| format!("{}: {e}", loose.display()))?;
        fs::rename(&partial, cached).map_err(|e| format!("{}: {e}", cached.display()))?;
        fs::write(marker, []).map_err(|e| e.to_string())?;
        return Ok(true);
    }
    if marker.exists() {
        let _ = fs::remove_file(cached);
        let _ = fs::remove_file(marker);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loose_file_wins_until_it_is_removed() {
        let root = std::env::temp_dir().join(format!("paraworld-overlay-{}", std::process::id()));
        let (cached, loose) = (root.join("cache/a.area"), root.join("game/a.area"));
        fs::create_dir_all(loose.parent().unwrap()).unwrap();
        fs::write(&loose, b"mod").unwrap();
        assert_eq!(overlay(&cached, &loose), Ok(true));
        assert_eq!(fs::read(&cached).unwrap(), b"mod");
        assert_eq!(loose_files(&root.join("game")), [PathBuf::from("a.area")]);
        fs::remove_file(&loose).unwrap();
        assert_eq!(overlay(&cached, &loose), Ok(false));
        assert!(!cached.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stored_and_deflated_blocks_are_checked_against_their_size() {
        assert_eq!(decompress(1, vec![1, 2, 3], 3), Ok(vec![1, 2, 3]));
        assert!(decompress(1, vec![1, 2], 3).is_err());
        // Raw deflate of "aaaa".
        assert_eq!(decompress(3, vec![0x4B, 0x04, 0x02, 0x00], 4), Ok(b"aaaa".to_vec()));
        assert!(decompress(9, Vec::new(), 0).is_err());
    }

    /// `cargo test -p wildstar_formats -- --ignored` with the client present:
    /// compares archive reads with the separately extracted tree.
    #[test]
    #[ignore]
    fn real_archive_matches_the_extracted_files() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        let (cache, names) = mount(&root.join("WildStar/Patch/ClientData")).unwrap();
        assert!(names.len() > 100_000, "{}", names.len());
        let mut kinds = std::collections::BTreeSet::new();
        for name in ["Map/Eastern/Eastern.4743.area", "DB/World.tbl", "DB/WorldLayer.tbl",
            "Art/Dev/MaterialData.tex"] {
            let path = cache.join(name);
            ensure(&path).unwrap();
            let expected = fs::read(root.join("WoWClient/ClientData").join(name)).unwrap();
            assert!(fs::read(&path).unwrap() == expected, "{name}");
            kinds.insert(name.rsplit('.').next().unwrap());
        }
        assert_eq!(kinds.len(), 3);
    }
}
