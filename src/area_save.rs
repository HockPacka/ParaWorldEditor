//! Writing the open AREA: one path for every kind of edit, and a file is
//! produced even when nothing changed.
use std::path::Path;

use wildstar_formats::area::RawArea;

use crate::clutter_paint::ClutterPaint;
use crate::terrain_paint::TerrainPaint;

type Written = Result<crate::streaming::Composed, String>;

enum Work { Running(std::thread::JoinHandle<Written>), Done(Written) }

/// The edited tile packed on a thread, so the autosave does not stop the picture.
#[derive(Default)]
pub struct Ahead(Option<(Key, Work)>);

/// The state of the edits the bytes were made from.
pub type Key = (Option<std::path::PathBuf>, [u64; 6]);

impl Ahead {
    pub fn key(edit: &crate::terrain_edit::TerrainEdit, paint: &TerrainPaint, clutter: &ClutterPaint) -> Key {
        (edit.source.clone(), [edit.revision, edit.pushes, paint.revision, paint.pushes, clutter.revision, clutter.pushes])
    }
    pub fn start(&mut self, key: Key, work: impl FnOnce() -> Written + Send + 'static) {
        self.0 = Some((key, Work::Running(std::thread::spawn(work))));
    }
    /// `None` when nothing was started for this state, else whether it is finished.
    pub fn ready(&mut self, key: &Key) -> Option<bool> {
        let (made, work) = self.0.take_if(|(made, _)| made == key)?;
        let work = match work {
            Work::Running(job) if job.is_finished() =>
                Work::Done(job.join().unwrap_or_else(|_| Err("packing the tile failed".into()))),
            other => other,
        };
        let done = matches!(work, Work::Done(_));
        self.0 = Some((made, work));
        Some(done)
    }
    /// The finished bytes for this state of the edits, once.
    pub fn take(&mut self, key: &Key) -> Option<Written> {
        if self.ready(key) != Some(true) { return None; }
        match self.0.take() { Some((_, Work::Done(written))) => Some(written), _ => None }
    }
}

/// The bytes of `area` with all edits applied and a summary of them.
pub fn compose(area: &RawArea, heights: &[(usize, usize, f32)], paint: &mut TerrainPaint,
    clutter: &ClutterPaint) -> Result<(Vec<u8>, String), String> {
    let mut done = Vec::new();
    let mut bytes = if paint.dirty() {
        let (bytes, cells) = paint.build_native_bytes(area, heights)?;
        done.push(format!("{cells} texture cells"));
        done.extend(paint.export_warnings.iter().map(|w|format!("Note: {w}")));
        bytes
    } else if !heights.is_empty() {
        area.with_height_changes(heights)?
    } else {
        area.original.clone()
    };
    if !heights.is_empty() {
        done.push(format!("{} height points", heights.len()));
    }
    if clutter.dirty() {
        bytes = clutter.merge_bytes(bytes)?;
        done.push("clutter".into());
    }
    let reread = RawArea::from_bytes(bytes.clone())?;
    if reread.cell_count() != area.cell_count() || reread.prop_count() != area.prop_count() {
        return Err("AREA validation failed: cell or prop count changed".into());
    }
    let summary = if done.is_empty() { "no changes, content as loaded".into() } else { done.join(", ") };
    Ok((bytes, summary))
}

/// Write `bytes` to `path` and read them back. An existing file is only
/// replaced when `replace` says it is one of the editor's own.
pub fn write(path: &Path, bytes: &[u8], replace: bool) -> Result<(), String> {
    // The client draws the compressed companions of the weight and colour maps; tiles
    // the editor made have only the raw ones, which show as one flat colour in game.
    let upgraded = wildstar_formats::area::texture_write::with_companions(bytes)?;
    let bytes = upgraded.as_deref().unwrap_or(bytes);
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if path.extension().and_then(|e| e.to_str()).is_none_or(|e| !e.eq_ignore_ascii_case("area")) {
        return Err("Choose an .area destination".into());
    }
    if !replace && path.exists() {
        return Err(format!("{} already exists, originals are never overwritten. Choose a new name.",
            path.display()));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(fail)?;
    }
    // The packer ignores `.new.area`, so a half written file is never used.
    let partial = path.with_extension("new.area");
    std::fs::write(&partial, bytes).map_err(fail)?;
    std::fs::rename(&partial, path).map_err(fail)?;
    if std::fs::read(path).map_err(fail)? != bytes {
        return Err(format!("{}: the file on disk differs from what was written", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wildstar_formats::area::builder::AreaBuilder;

    #[test]
    fn a_file_appears_with_and_without_changes() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let folder = std::env::temp_dir().join(format!("paraworld-save-{}", std::process::id()));
        let file = folder.join("Map").join("Test").join("Test.4040.area");
        let (mut paint, clutter) = (TerrainPaint::default(), ClutterPaint::default());

        let (bytes, summary) = compose(&area, &[], &mut paint, &clutter).unwrap();
        assert!(summary.starts_with("no changes"));
        write(&file, &bytes, false).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), area.original);

        let (bytes, _) = compose(&area, &[(3, 3, 25.0)], &mut paint, &clutter).unwrap();
        assert!(write(&file, &bytes, false).is_err(), "not ours, keep it");
        write(&file, &bytes, true).unwrap();
        assert_ne!(std::fs::read(&file).unwrap(), area.original);
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// `cargo test -p ParaWorldEditor real_tile -- --ignored`, with `WildStar/` present.
    #[test]
    #[ignore]
    fn real_tile_is_saved_from_the_archive() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (cache, _) = wildstar_formats::archive::mount(&root.join("WildStar/Patch/ClientData")).unwrap();
        let area = RawArea::from_path(&cache.join("Map/Eastern/Eastern.3848.area")).unwrap();
        let folder = std::env::temp_dir().join(format!("paraworld-real-{}", std::process::id()));
        let file = folder.join("Eastern.3848.area");
        let (mut paint, clutter) = (TerrainPaint::default(), ClutterPaint::default());
        let (bytes, summary) = compose(&area, &[(100, 100, 250.0)], &mut paint, &clutter).unwrap();
        write(&file, &bytes, false).unwrap();
        let saved = RawArea::from_path(&file).unwrap();
        assert_eq!(saved.cell_count(), area.cell_count());
        println!("{summary}: {} bytes", bytes.len());
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// `cargo test -p ParaWorldEditor heavy_texture -- --ignored`: hard texture strokes
    /// all over a real tile must still save.
    #[test]
    #[ignore]
    fn heavy_texture_painting_is_saved() {
        use wildstar_formats::assets::{AssetIndex, AssetRoots};
        let client = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../WildStar/Client64");
        let index = AssetIndex::build(AssetRoots::discover(&client.canonicalize().unwrap()).unwrap());
        for name in ["map/eastern/eastern.3747.area", "map/eastern/eastern.3647.area",
            "map/eastern/eastern.3848.area"] {
            let area = RawArea::from_path(&index.resolve(name).unwrap().path).unwrap();
            let data = crate::terrain_material::bake(&area, &index).unwrap().splat.unwrap();
            let mut paint = TerrainPaint::default();
            paint.load(&area, &data.authoring_weights, bevy::math::Vec2::ZERO).unwrap();
            let ids: Vec<u32> = area.cells.iter().flatten().filter_map(|c| c.layers())
                .flatten().filter(|&id| id != 0).take(64).collect();
            for (n, step) in (0..60).enumerate() {
                let at = bevy::math::Vec2::new((step % 10) as f32 * 45.0 - 200.0,
                    (step / 10) as f32 * 70.0 - 180.0);
                paint.begin();
                paint.brush_ext(at, ids[n % ids.len()], 14.0, 1.0, 0.6, 0.5, 0.2, None, 0, false);
                paint.end();
            }
            assert!(paint.dirty());
            let (bytes, summary) = compose(&area, &[(10, 10, 200.0)], &mut paint,
                &ClutterPaint::default()).expect(name);
            RawArea::from_bytes(bytes).unwrap();
            println!("{name}: {summary}");
        }
    }
}
