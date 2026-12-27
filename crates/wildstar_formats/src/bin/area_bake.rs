//! `area_bake <folder with *.bake> <out folder>`: tiles of a map made by a program.
//! Beside `<name>.bake` (see `area::raster`) may lie `<name>.objects` with one object per line:
//! model, x, y, z, qx, qy, qz, qw, scale, reach - tab separated. Writes `Map.ZZXX.area`.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use wildstar_formats::area::raster::{Placed, TileRaster};

fn objects(path: &Path) -> Result<Vec<Placed>, String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(Vec::new()) };
    text.lines().filter(|l| !l.trim().is_empty()).map(|line| {
        let part: Vec<&str> = line.split('\t').collect();
        let number: Vec<f32> = part.iter().skip(1).filter_map(|p| p.parse().ok()).collect();
        let [x, y, z, qx, qy, qz, qw, scale, reach] = number[..] else { return Err(format!("{}: {line}", path.display())) };
        Ok(Placed { model: part[0].into(), position: [x, y, z], rotation: [qx, qy, qz, qw], scale, reach })
    }).collect()
}

fn bake(file: &Path, out: &Path) -> Result<(), String> {
    let raster = TileRaster::read(&std::fs::read(file).map_err(|e| e.to_string())?)?;
    let bytes = raster.build(&objects(&file.with_extension("objects"))?)?;
    let [x, z] = raster.tile;
    std::fs::write(out.join(format!("Map.{z:02x}{x:02x}.area")), bytes).map_err(|e| e.to_string())
}

fn main() {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [from, out] = &args[..] else { eprintln!("area_bake <folder with *.bake> <out folder>"); std::process::exit(2) };
    let files: Vec<PathBuf> = std::fs::read_dir(from).into_iter().flatten().flatten().map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|e| e == "bake")).collect();
    let _ = std::fs::create_dir_all(out);
    let (next, failed) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(4).max(1);
    std::thread::scope(|s| for _ in 0..threads {
        s.spawn(|| while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            if let Err(e) = bake(file, out) { failed.fetch_add(1, Ordering::Relaxed); eprintln!("{}: {e}", file.display()); }
        });
    });
    let failed = failed.into_inner();
    println!("{} tiles, {failed} failed", files.len() - failed);
    if failed > 0 || files.is_empty() { std::process::exit(1); }
}
