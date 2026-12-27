//! Unsaved tiles are written to a recovery folder every minute, outside the
//! game folder. A save removes them; after a crash, or after closing without
//! saving, the next start offers them again.
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy_egui::egui;

const EVERY: Duration = Duration::from_secs(60);
const LIST: &str = "tiles.txt";
/// How long discarded work can still be found.
const KEPT: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// A composed tile: the AREA it was loaded from, its bytes and what changed.
pub type Tile = (PathBuf, Vec<u8>, String);

pub struct Autosave {
    last: Instant,
    /// Content that is already on disk, saved or autosaved.
    known: u64,
    /// Recovery left behind by an earlier run, until the user decides.
    offer: Option<Vec<(PathBuf, PathBuf)>>,
    checked: bool,
}

impl Default for Autosave {
    fn default() -> Self {
        Self { last: Instant::now(), known: 0, offer: None, checked: false }
    }
}

fn folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("ParaWorldEditor").join("autosave"))
}

fn fingerprint(tiles: &[Tile]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for (path, bytes, _) in tiles {
        path.hash(&mut hasher);
        bytes.hash(&mut hasher);
    }
    hasher.finish()
}

/// Write `tiles` and the list of the files they belong to. `target` gives the
/// file a restore has to replace.
fn write(folder: &Path, tiles: &[Tile], target: &dyn Fn(&Path) -> Option<PathBuf>) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let mut list = String::new();
    for (i, (source, bytes, _)) in tiles.iter().enumerate() {
        let Some(target) = target(source) else { continue };
        let Some(name) = source.file_name() else { continue };
        let copy = format!("{i}-{}", name.to_string_lossy());
        std::fs::write(folder.join(&copy), bytes).map_err(|e| e.to_string())?;
        list.push_str(&format!("{copy}\t{}\n", target.display()));
    }
    // The list comes last, so a half written autosave is never offered.
    std::fs::write(folder.join(LIST), list).map_err(|e| e.to_string())
}

/// Pairs of recovery file and target that are still complete.
fn read(folder: &Path) -> Vec<(PathBuf, PathBuf)> {
    std::fs::read_to_string(folder.join(LIST)).unwrap_or_default().lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(copy, target)| (folder.join(copy), PathBuf::from(target)))
        .filter(|(copy, _)| copy.is_file())
        .collect()
}

/// Put the recovered tiles in place. What they replace goes to `before`.
fn restore(folder: &Path, files: &[(PathBuf, PathBuf)]) -> Result<usize, String> {
    let before = folder.join("before");
    std::fs::create_dir_all(&before).map_err(|e| e.to_string())?;
    for (copy, target) in files {
        if target.is_file() && let Some(name) = copy.file_name() {
            std::fs::copy(target, before.join(name)).map_err(|e| e.to_string())?;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(copy, target).map_err(|e| e.to_string())?;
        // The working copy of a .ParaT tile is made anew when the map is opened.
        if let Some(parat) = crate::parat::linked(target) { crate::parat::save(target, &parat)?; }
    }
    Ok(files.len())
}

/// Put a recovery nobody wants aside, so that a wrong click loses nothing, and
/// remove those put aside long ago. Returns where it lies now.
fn put_aside(folder: &Path, files: &[(PathBuf, PathBuf)]) -> Result<PathBuf, String> {
    let all = folder.join("discarded");
    for old in std::fs::read_dir(&all).into_iter().flatten().flatten() {
        let age = old.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|age| age > KEPT) && old.path().join(LIST).is_file() { let _ = std::fs::remove_dir_all(old.path()); }
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs());
    let place = all.join(now.to_string());
    std::fs::create_dir_all(&place).map_err(|e| e.to_string())?;
    for (copy, _) in files {
        std::fs::rename(copy, place.join(copy.file_name().ok_or("no file name")?)).map_err(|e| e.to_string())?;
    }
    std::fs::rename(folder.join(LIST), place.join(LIST)).map_err(|e| e.to_string())?;
    Ok(place)
}

impl Autosave {
    pub fn due(&self) -> bool {
        self.offer.is_none() && self.last.elapsed() >= EVERY
    }

    /// Keep the tiles when they differ from what is on disk already.
    pub fn keep(&mut self, tiles: Vec<Tile>, target: &dyn Fn(&Path) -> Option<PathBuf>) -> Option<String> {
        self.last = Instant::now();
        let tiles: Vec<Tile> = tiles.into_iter()
            .filter(|t| t.2 != "no changes, content as loaded").collect();
        if tiles.is_empty() { return None; }
        let now = fingerprint(&tiles);
        if now == self.known { return None; }
        let folder = folder()?;
        Some(match write(&folder, &tiles, target) {
            Ok(()) => {
                self.known = now;
                format!("Autosaved {} tile(s)", tiles.len())
            }
            Err(error) => format!("Autosave failed: {error}"),
        })
    }

    /// The tiles are saved: nothing left to recover.
    pub fn saved(&mut self, tiles: &[Tile]) {
        let changed: Vec<Tile> = tiles.iter()
            .filter(|t| t.2 != "no changes, content as loaded").cloned().collect();
        self.known = fingerprint(&changed);
        self.last = Instant::now();
        if let Some(folder) = folder() {
            let _ = std::fs::remove_file(folder.join(LIST));
        }
    }

    /// The window that offers what an earlier run left behind. Returns a status text.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<String> {
        if !self.checked {
            self.checked = true;
            self.offer = folder().map(|f| read(&f)).filter(|files| !files.is_empty());
        }
        let files = self.offer.as_ref()?;
        let mut choice = None;
        egui::Window::new("Unsaved work found")
            .id(egui::Id::new("paraworld-recovery"))
            .collapsible(false).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label("The editor was closed with changes that were not saved:");
                for (_, target) in files {
                    ui.small(target.display().to_string());
                }
                ui.label("Restore writes them into these files. The old files are kept. Discarded work is kept for 14 days.");
                ui.horizontal(|ui| {
                    if ui.button("Restore").clicked() { choice = Some(true); }
                    if ui.button("Discard").clicked() { choice = Some(false); }
                });
            });
        let choice = choice?;
        let folder = folder()?;
        let text = if choice {
            match restore(&folder, files) {
                Ok(count) => format!("Restored {count} tile(s). Open them again to see the changes."),
                Err(error) => return Some(format!("Restore failed: {error}")),
            }
        } else {
            match put_aside(&folder, files) {
                Ok(place) => format!("Unsaved work discarded. It is kept for 14 days in {}", place.display()),
                // The offer stays: rather ask again than lose it.
                Err(error) => return Some(format!("Not discarded: {error}")),
            }
        };
        let _ = std::fs::remove_file(folder.join(LIST));
        self.offer = None;
        self.last = Instant::now();
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recovery_is_written_read_and_restored() {
        let base = std::env::temp_dir().join(format!("paraworld-autosave-{}", std::process::id()));
        let (recovery, game) = (base.join("autosave"), base.join("game"));
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("T.4040.area"), b"old").unwrap();
        let tiles = vec![(PathBuf::from("Map/T/T.4040.area"), b"new".to_vec(), "1 point".to_string())];
        write(&recovery, &tiles, &|s| Some(game.join(s.file_name().unwrap()))).unwrap();
        let files = read(&recovery);
        assert_eq!(files.len(), 1);
        assert_eq!(restore(&recovery, &files).unwrap(), 1);
        assert_eq!(std::fs::read(game.join("T.4040.area")).unwrap(), b"new");
        assert_eq!(std::fs::read(recovery.join("before").join("0-T.4040.area")).unwrap(), b"old");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn discarded_work_is_put_aside_whole() {
        let base = std::env::temp_dir().join(format!("paraworld-discard-{}", std::process::id()));
        let tiles = vec![(PathBuf::from("Map/T/T.4040.area"), b"new".to_vec(), "1 point".to_string())];
        write(&base, &tiles, &|_| Some(base.join("T.4040.area"))).unwrap();
        let place = put_aside(&base, &read(&base)).unwrap();
        assert!(read(&base).is_empty(), "it is not offered again");
        assert_eq!(std::fs::read(place.join("0-T.4040.area")).unwrap(), b"new");
        assert_eq!(read(&place).len(), 1, "and can be offered from there");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
