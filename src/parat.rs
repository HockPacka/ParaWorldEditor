//! `.ParaT` tiles in the editor. A `.parat` is edited through a working `.area` beside it
//! (`.parat-work/<name>/`): opening creates that file with `tools/parat.py`, and every save
//! writes it back. A small link file says which `.parat` a working AREA belongs to.
use std::path::{Path, PathBuf};
use std::process::Command;

fn link_file(area: &Path) -> PathBuf {
    let mut name = area.as_os_str().to_owned();
    name.push(".paratlink");
    PathBuf::from(name)
}

/// The `.parat` this AREA is the working copy of.
pub fn linked(area: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(link_file(area)).ok()?;
    Some(PathBuf::from(text.trim())).filter(|p| !p.as_os_str().is_empty())
}

/// Working AREA for saving `source` as `target`; the tile position stays that of `source`.
pub fn work_area(target: &Path, source: &Path) -> PathBuf {
    let name = target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "tile".into());
    let tile = source.file_stem().and_then(|s| s.to_str())
        .and_then(|s| s.rsplit_once('.'))
        .map(|(_, t)| t)
        .filter(|t| t.len() == 4 && t.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or("4040");
    target.with_file_name(".parat-work").join(&name).join(format!("{name}.{tile}.area"))
}

pub(crate) fn run(args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let repository = crate::debug_client::repository().ok_or("tools/parat.py was not found")?;
    let mut command = Command::new("python");
    command.arg(repository.join("tools").join("parat.py")).args(args);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no console window
    let out = command.output().map_err(|e| format!("python did not start: {e}"))?;
    if !out.status.success() {
        let error = String::from_utf8_lossy(&out.stderr);
        return Err(error.lines().last().unwrap_or("parat.py failed").to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Create the working AREA of a `.parat` and return its path.
pub fn open(parat: &Path) -> Result<PathBuf, String> {
    let area = PathBuf::from(run(&["open".as_ref(), parat.as_os_str()])?);
    if !area.is_file() {
        return Err("parat.py gave no working file".into());
    }
    Ok(area)
}

/// The working AREAs of all tiles of a map folder.
pub fn open_map(folder: &Path) -> Result<Vec<PathBuf>, String> {
    Ok(run(&["openmap".as_ref(), folder.as_os_str()])?.lines().map(|l| PathBuf::from(l.trim())).filter(|p| p.is_file()).collect())
}

/// Write several working AREAs into their `.parat`, a few at a time.
pub fn save_all(pairs: &[(PathBuf, PathBuf)]) -> Vec<Result<(), String>> {
    let mut results = Vec::new();
    for group in pairs.chunks(4) {
        results.extend(std::thread::scope(|scope| {
            let jobs: Vec<_> = group.iter().map(|(area, parat)| scope.spawn(|| save(area, parat))).collect();
            jobs.into_iter().map(|j| j.join().unwrap_or_else(|_| Err("saving failed".into()))).collect::<Vec<_>>()
        }));
    }
    results
}

/// Store the plant sets of a material (JSON, see `set_clutter` in tools/parat.py).
pub fn set_plants(folder: &Path, material: u32, sets: &str) -> Result<(), String> {
    let id = material.to_string();
    run(&["setclutter".as_ref(), folder.as_os_str(), id.as_ref(), sets.as_ref()])?;
    crate::own_materials::set(Some(folder))
}

/// Counts what was saved.
pub fn saves() -> u64 { SAVES.load(std::sync::atomic::Ordering::Relaxed) }
static SAVES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Write the saved working AREA into its `.parat` and remember the pairing.
pub fn save(area: &Path, parat: &Path) -> Result<(), String> {
    let mut scenes = area.as_os_str().to_owned();
    scenes.push(".scenes");
    std::fs::write(&scenes, crate::godot_project::uids()).map_err(|e| format!("{}: {e}", Path::new(&scenes).display()))?;
    run(&["update".as_ref(), area.as_os_str(), parat.as_os_str()])?;
    SAVES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::fs::write(link_file(area), parat.to_string_lossy().as_bytes())
        .map_err(|e| format!("{}: {e}", area.display()))
}

/// A new map folder with one flat tile. Returns the working AREA of that tile.
pub fn new_map(folder: &Path) -> Result<PathBuf, String> {
    run(&["newmap".as_ref(), folder.as_os_str()])?;
    crate::own_materials::set(Some(folder))?;
    let target = folder.join("tiles").join("tile_4040.parat");
    let area = work_area(&target, &target);
    let bytes = wildstar_formats::area::builder::AreaBuilder::flat(0.0, 0).build()?;
    crate::area_save::write(&area, &bytes, true)?;
    save(&area, &target)?;
    Ok(area)
}

/// Copy a texture into the map folder and list it. Returns the material id.
pub fn add_material(folder: &Path, albedo: &Path, normal: Option<&Path>) -> Result<String, String> {
    let id = run(&["addmaterial".as_ref(), folder.as_os_str(), albedo.as_os_str(),
        normal.map_or_else(|| "".as_ref(), Path::as_os_str)])?;
    crate::own_materials::set(Some(folder))?;
    Ok(id)
}

/// Store changed material settings in the map folder.
pub fn set_material(folder: &Path, s: &crate::own_materials::Settings) -> Result<(), String> {
    let values = [s.id.to_string(), s.metres.to_string(), s.height_scale.to_string(),
        s.height_offset.to_string(), s.roughness.to_string(), s.surface.clone()];
    let mut args: Vec<&std::ffi::OsStr> = vec!["setmaterial".as_ref(), folder.as_os_str()];
    args.extend(values.iter().map(|v| v.as_ref() as &std::ffi::OsStr));
    run(&args)?;
    crate::own_materials::set(Some(folder))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PARAT_TEST_MAP = an empty folder, PARAT_TEST_TEXTURES = two PNG paths separated by `;`.
    #[test]
    #[ignore]
    fn makes_a_map_folder_with_own_textures() {
        let folder = PathBuf::from(std::env::var("PARAT_TEST_MAP").expect("PARAT_TEST_MAP"));
        let textures = std::env::var("PARAT_TEST_TEXTURES").expect("PARAT_TEST_TEXTURES");
        let area = new_map(&folder).unwrap();
        let ids: Vec<u32> = textures.split(';')
            .map(|t| add_material(&folder, Path::new(t), None).unwrap().parse().unwrap()).collect();
        assert_eq!(crate::own_materials::layers().len(), 2);
        let mut changed = crate::own_materials::settings()[0].clone();
        changed.metres = 6.5;
        changed.height_scale = 2.0;
        changed.roughness = 0.4;
        changed.surface = "stone".into();
        set_material(&folder, &changed).unwrap();
        assert!(crate::own_materials::settings().contains(&changed));
        let grid = 257;
        let heights = (0..grid * grid).map(|i| {
            let (x, z) = ((i % grid) as f32 * 2.0, (i / grid) as f32 * 2.0);
            18.0 * (x / 60.0).sin() * (z / 80.0).cos() + 20.0
        }).collect();
        let bytes = wildstar_formats::area::builder::AreaBuilder::flat(0.0, ids[0])
            .with_heights(heights).build().unwrap();
        crate::area_save::write(&area, &bytes, true).unwrap();
        save(&area, &folder.join("tiles").join("tile_4040.parat")).unwrap();
        println!("WORK={}", area.display());
    }

    #[test]
    fn working_area_keeps_the_tile_position() {
        let area = work_area(Path::new("C:/maps/hills.parat"), Path::new("C:/x/Test.3d37.area"));
        assert_eq!(area, Path::new("C:/maps/.parat-work/hills/hills.3d37.area"));
        let area = work_area(Path::new("C:/maps/hills.parat"), Path::new("C:/x/untitled.area"));
        assert!(area.ends_with("hills.4040.area"));
    }

    /// Needs python with numpy: `cargo test parat -- --ignored`, PARAT_TEST_AREA = any `.area`.
    #[test]
    #[ignore]
    fn saved_area_goes_into_parat_and_back() {
        let source = PathBuf::from(std::env::var("PARAT_TEST_AREA").expect("PARAT_TEST_AREA"));
        let folder = std::env::temp_dir().join(format!("parat-test-{}", std::process::id()));
        let target = folder.join("tile.parat");
        let work = work_area(&target, &source);
        let bytes = std::fs::read(&source).unwrap();
        crate::area_save::write(&work, &bytes, true).unwrap();
        save(&work, &target).unwrap();
        assert_eq!(linked(&work), Some(target.clone()));
        let written = std::fs::read(&work).unwrap();
        std::fs::remove_file(&work).unwrap();
        assert_eq!(open(&target).unwrap().canonicalize().unwrap(), work.canonicalize().unwrap());
        assert_eq!(std::fs::read(&work).unwrap(), written);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
