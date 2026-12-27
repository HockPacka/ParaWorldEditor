//! The scenes of a Godot project as objects of the editor. Godot itself, run without a window,
//! turns each scene into a small GLB (`godot_look.gd`); those and a list of all scenes are kept
//! in the editor's own folder. The project is only read. Objects are named by their `res://` path.
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, mpsc};
use std::time::Duration;

use bevy_egui::egui;
use serde::{Deserialize, Serialize};

const SCRIPT: &str = include_str!("godot_look.gd");
/// A scene that says nothing for this long is given up.
const PATIENCE: Duration = Duration::from_secs(240);

/// One scene as the script reports it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scene {
    pub path: String,
    /// `ready`, `effect` (only lights or particles), `nothing`, `map`, `flat`, or what went wrong.
    pub state: String,
    /// The GLB in the cache folder.
    pub file: String,
    pub uid: String,
    pub low: [f32; 3],
    pub high: [f32; 3],
    pub lights: u32,
    pub effects: u32,
    pub solid: bool,
    /// Fingerprint of the scene and all it is made of.
    pub print: String,
}

#[derive(Default)]
struct Project {
    asked: bool,
    folder: Option<PathBuf>,
    godot: Option<PathBuf>,
    scenes: HashMap<String, Scene>,
    /// Counts up whenever `scenes` changes.
    version: u64,
    /// Scenes whose pictures are out of date.
    changed: Vec<String>,
    running: bool,
    stop: bool,
    child: Option<Child>,
    done: usize,
    total: usize,
    now: String,
    message: String,
    checked: bool,
    /// Scenes on the open map without a look; they come first.
    wanted: HashSet<String>,
}

static PROJECT: Mutex<Option<Project>> = Mutex::new(None);

struct Lock(MutexGuard<'static, Option<Project>>);
impl std::ops::Deref for Lock {
    type Target = Project;
    fn deref(&self) -> &Project { self.0.as_ref().expect("filled by project()") }
}
impl std::ops::DerefMut for Lock {
    fn deref_mut(&mut self) -> &mut Project { self.0.as_mut().expect("filled by project()") }
}

fn project() -> Lock {
    let mut guard = PROJECT.lock().unwrap_or_else(|e| e.into_inner());
    let project = guard.get_or_insert_with(Project::default);
    if !project.asked {
        project.asked = true;
        #[cfg(not(test))]
        if let Some(text) = settings().and_then(|f| std::fs::read_to_string(f).ok()) {
            for line in text.lines() {
                match line.split_once('=') {
                    Some(("project", folder)) => project.folder = Some(folder.into()),
                    Some(("godot", file)) => project.godot = Some(file.into()),
                    _ => {}
                }
            }
        }
        project.folder = project.folder.take().filter(|f| f.join("project.godot").is_file());
        project.scenes = project.folder.as_deref().and_then(cache).map(|c| read_list(&c)).unwrap_or_default();
    }
    Lock(guard)
}

fn own_folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("ParaWorldEditor"))
}
fn settings() -> Option<PathBuf> { own_folder().map(|f| f.join("godot_project.txt")) }

/// Each project has its own folder of looks.
fn cache(project: &Path) -> Option<PathBuf> {
    let name = project.file_name()?.to_string_lossy().into_owned();
    // FNV-1a: the name of the folder has to be the same in every version of the editor.
    let hash = project.to_string_lossy().to_lowercase().replace('\\', "/").bytes()
        .fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
    Some(own_folder()?.join("godot").join(format!("{name}-{hash:016x}")))
}

fn read_list(cache: &Path) -> HashMap<String, Scene> {
    parse_list(&std::fs::read_to_string(cache.join("scenes.txt")).unwrap_or_default())
}
fn parse_list(text: &str) -> HashMap<String, Scene> {
    text.lines().filter_map(|l| serde_json::from_str::<Scene>(l).ok()).map(|s| (s.path.clone(), s)).collect()
}
fn write_list(cache: &Path, scenes: &HashMap<String, Scene>) -> Result<(), String> {
    let mut lines: Vec<String> = scenes.values().filter_map(|s| serde_json::to_string(s).ok()).collect();
    lines.sort_unstable();
    let next = cache.join("scenes.new");
    std::fs::write(&next, lines.join("\n")).map_err(|e| format!("{}: {e}", next.display()))?;
    std::fs::rename(&next, cache.join("scenes.txt")).map_err(|e| e.to_string())
}

/// Whether an object is a scene of the Godot project and no model of the game client.
pub fn is_scene(path: &str) -> bool { path.starts_with("res://") }

pub fn scene(path: &str) -> Option<Scene> { project().scenes.get(path).cloned() }

/// Name of the look in its current state, for caches.
pub fn look_key(path: &str) -> String {
    format!("{path}#{}", project().scenes.get(path).map_or("", |s| &s.print))
}

/// The GLB of a scene.
pub fn look(path: &str) -> Option<Vec<u8>> {
    let file = {
        let project = project();
        let scene = project.scenes.get(path).filter(|s| !s.file.is_empty())?;
        cache(project.folder.as_deref()?)?.join(&scene.file)
    };
    std::fs::read(file).ok()
}

/// The project and all its scenes, unless they are being read just now.
pub fn all() -> Option<(PathBuf, Vec<Scene>)> {
    let project = project();
    if project.running { return None; }
    Some((project.folder.clone()?, project.scenes.values().cloned().collect()))
}

pub fn version() -> u64 { project().version }

/// Whether a scene stands in the browser, and with `all` also those with nothing to see.
fn listed(scene: &Scene, all: bool) -> bool {
    scene.state == "ready" || all && matches!(scene.state.as_str(), "effect" | "nothing")
}
pub fn paths(all: bool) -> Vec<String> {
    let mut list: Vec<String> = project().scenes.values().filter(|s| listed(s, all)).map(|s| s.path.clone()).collect();
    list.sort_unstable();
    list
}

/// Whether scenes may stand in what is open: only a `.ParaT` tile can hold them.
pub fn fits(source: Option<&Path>) -> bool {
    source.is_some_and(|s| crate::parat::linked(s).is_some())
}

/// The scenes among the objects to save, which a WildStar file must not get.
pub fn refuse<'a>(models: impl Iterator<Item = Option<&'a str>>) -> Result<(), String> {
    match models.flatten().filter(|m| is_scene(m)).count() {
        0 => Ok(()),
        n => Err(format!("{n} objects are scenes of your Godot project. Only .ParaT maps can hold them: remove them, or use File > Save as .ParaT.")),
    }
}

/// `path<TAB>uid` for all scenes that have one.
pub fn uids() -> String {
    project().scenes.values().filter(|s| !s.uid.is_empty()).map(|s| format!("{}\t{}\n", s.path, s.uid)).collect()
}

/// Scenes redone since the last call.
pub fn take_changed() -> Vec<String> {
    let mut project = project();
    if project.changed.is_empty() { return Vec::new(); }
    std::mem::take(&mut project.changed)
}

pub fn report(path: &str) -> Vec<String> {
    let Some(scene) = scene(path) else { return vec![format!("{path}: not in the Godot project")] };
    let size: Vec<String> = (0..3).map(|i| format!("{:.2}", scene.high[i] - scene.low[i])).collect();
    vec![
        format!("Scene: {path}"),
        format!("UID: {}", if scene.uid.is_empty() { "none" } else { &scene.uid }),
        format!("State: {}", scene.state),
        format!("Size: {} m", size.join(" x ")),
        format!("Lights: {} | effects: {} | collision: {}", scene.lights, scene.effects, if scene.solid { "yes" } else { "no" }),
        "Simplified look; Godot shows the real scene.".into(),
    ]
}

/// A Godot 4 the user has running, else one on the PATH.
fn find_godot() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let mut command = Command::new("powershell.exe");
        command.args(["-NoProfile", "-NonInteractive", "-Command",
            "Get-Process godot* -ErrorAction SilentlyContinue | ForEach-Object { $_.Path }"]);
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
        if let Ok(out) = command.output() {
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            if let Some(file) = text.lines().map(|l| PathBuf::from(l.trim())).find(|p| p.is_file()) { return Some(file); }
        }
    }
    let names: &[&str] = if cfg!(windows) { &["godot.exe", "godot4.exe"] } else { &["godot", "godot4"] };
    std::env::split_paths(&std::env::var_os("PATH")?).flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file())
}

fn remember(project: &Project) -> Result<(), String> {
    let file = settings().ok_or("No settings folder")?;
    if let Some(folder) = file.parent() { std::fs::create_dir_all(folder).map_err(|e| e.to_string())?; }
    let line = |name: &str, path: &Option<PathBuf>| path.as_ref().map(|p| format!("{name}={}\n", p.display())).unwrap_or_default();
    std::fs::write(file, line("project", &project.folder) + line("godot", &project.godot).as_str()).map_err(|e| e.to_string())
}

/// Use this project (its folder or `project.godot`).
pub fn open(folder: &Path) -> Result<(), String> {
    let folder = if folder.is_file() { folder.parent().unwrap_or(folder) } else { folder };
    if !folder.join("project.godot").is_file() { return Err("There is no project.godot in this folder".into()); }
    let mut project = project();
    if project.running { return Err("Wait until the scenes are read, or stop it".into()); }
    project.scenes = cache(folder).map(|c| read_list(&c)).unwrap_or_default();
    project.folder = Some(folder.to_path_buf());
    project.version += 1;
    project.checked = false;
    project.message.clear();
    remember(&project)
}

/// The Godot project a map lies in.
fn around(map: &Path) -> Option<&Path> { map.ancestors().find(|f| f.join("project.godot").is_file()) }

/// A `.ParaT` map was opened: use the Godot project it lies in, and read scenes that are
/// new or changed since the last time.
pub fn for_map(map: &Path) {
    let Some(folder) = around(map) else { return };
    let same = project().folder.as_deref().is_some_and(|f| cache(f) == cache(folder));
    if !same { let _ = open(folder); }
    project().checked = false;
    // Models that were made again in the meantime must not stay on the map in their old shape.
    #[cfg(not(test))]
    refresh_after(Duration::from_secs(3));
}

/// Whether the look of this scene is still to come. Asks Godot for it if nobody did yet.
pub fn awaited(path: &str) -> bool {
    let (known, running, ask) = {
        let mut p = project();
        let (known, ask) = (p.scenes.contains_key(path), p.folder.is_some() && !p.checked);
        if !known && (p.running || ask) && !p.wanted.contains(path) { p.wanted.insert(path.to_owned()); }
        (known, p.running, ask)
    };
    // A moment for the other objects of the map to tell what they need.
    if !known && !running && ask { refresh_after(Duration::from_secs(3)); }
    !known && (running || ask)
}

/// Bring the looks up to date in the background.
pub fn refresh() { refresh_after(Duration::ZERO) }

fn refresh_after(pause: Duration) {
    let mut project = project();
    if project.running || project.folder.is_none() { return; }
    project.running = true;
    project.checked = true;
    project.stop = false;
    (project.done, project.total) = (0, 0);
    project.now.clear();
    project.message = "Looking for changed scenes".into();
    drop(project);
    std::thread::spawn(move || {
        std::thread::sleep(pause);
        let result = work();
        let mut project = self::project();
        project.running = false;
        project.wanted.clear();
        project.child = None;
        project.message = result.unwrap_or_else(|e| e);
    });
}

/// Also called when the editor closes.
pub fn stop() {
    let mut project = project();
    project.stop = true;
    if let Some(child) = &mut project.child { let _ = child.kill(); }
}

fn work() -> Result<String, String> {
    let (folder, godot) = { let p = project(); (p.folder.clone().ok_or("No project")?, p.godot.clone()) };
    if !folder.join(".godot").is_dir() {
        return Err("Open the project in Godot once first, so that its files are imported".into());
    }
    let godot = match godot.filter(|g| g.is_file()) {
        Some(godot) => godot,
        None => {
            let found = find_godot().ok_or("Godot was not found. Choose it with \"Godot program...\"")?;
            let mut project = project();
            project.godot = Some(found.clone());
            remember(&project)?;
            found
        }
    };
    let cache = cache(&folder).ok_or("No settings folder")?;
    // The game's own user:// folder stays untouched: Godot gets another one.
    let user = cache.join("user");
    std::fs::create_dir_all(&user).map_err(|e| format!("{}: {e}", user.display()))?;
    let script = cache.join("look.gd");
    std::fs::write(&script, SCRIPT).map_err(|e| format!("{}: {e}", script.display()))?;

    let mut made = 0;
    let mut given_up = 0;
    loop {
        match pass(&folder, &godot, &cache, &user, &script, &mut made)? {
            None => break,
            // The scene Godot fell over is marked and left out; the next pass goes on after it.
            Some(_) if given_up < 20 => given_up += 1,
            Some(path) => return Err(format!("Godot stopped too often, last at {path}")),
        }
    }
    tidy(&cache);
    let project = project();
    let count = |f: &dyn Fn(&Scene) -> bool| project.scenes.values().filter(|s| f(s)).count();
    let failed = count(&|s| !matches!(s.state.as_str(), "ready" | "effect" | "nothing" | "map" | "flat"));
    let mut text = format!("{} scenes ready, {made} of them new", count(&|s| s.state == "ready"));
    if failed > 0 { text += &format!(", {failed} not readable"); }
    Ok(text)
}

/// One run of Godot. Gives the scene it broke down at, if it did.
fn pass(folder: &Path, godot: &Path, cache: &Path, user: &Path, script: &Path, made: &mut usize)
    -> Result<Option<String>, String> {
    let known: String = project().scenes.values()
        .filter(|s| s.file.is_empty() || cache.join(&s.file).is_file())
        .map(|s| format!("{}\t{}\n", s.print, s.path)).collect();
    std::fs::write(cache.join("known.txt"), known).map_err(|e| e.to_string())?;
    let first: Vec<String> = project().wanted.iter().cloned().collect();
    std::fs::write(cache.join("first.txt"), first.join("\n")).map_err(|e| e.to_string())?;
    let mut command = Command::new(godot);
    command.arg("--headless").arg("--path").arg(folder).arg("--script").arg(script).arg("--").arg(cache)
        .env("APPDATA", user).env("LOCALAPPDATA", user).env("XDG_DATA_HOME", user).env("XDG_CONFIG_HOME", user)
        .env("XDG_CACHE_HOME", user)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    // No console window, and below normal priority so that the editor stays smooth.
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000 | 0x0000_4000);
    let mut child = command.spawn().map_err(|e| format!("{}: {e}", godot.display()))?;
    let out = child.stdout.take().ok_or("Godot has no output")?;
    {
        let mut project = project();
        if project.stop { let _ = child.kill(); }
        project.child = Some(child);
    }
    let (send, lines) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = BufReader::new(out);
        let mut line = Vec::new();
        while out.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            if send.send(String::from_utf8_lossy(&line).trim().to_string()).is_err() { break; }
            line.clear();
        }
    });

    let mut seen = HashSet::new();
    let mut open: Option<Scene> = None;
    let mut ended = false;
    let mut unsaved = 0;
    loop {
        let line = match lines.recv_timeout(PATIENCE) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(child) = &mut project().child { let _ = child.kill(); }
                break;
            }
        };
        let Some((what, about)) = line.strip_prefix("PARALOOK ").and_then(|l| l.split_once(' ')) else { continue };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(about) else { continue };
        let mut project = project();
        match what {
            "KEEP" => { seen.insert(value["path"].as_str().unwrap_or_default().to_string()); }
            "COUNT" => {
                (project.done, project.total) = (0, value["count"].as_f64().unwrap_or(0.0) as usize);
                project.message.clear();
            }
            "START" => {
                let scene: Scene = serde_json::from_value(value).map_err(|e| e.to_string())?;
                project.now = scene.path.clone();
                open = Some(scene);
            }
            "DONE" => {
                let mut scene: Scene = serde_json::from_value(value).map_err(|e| e.to_string())?;
                scene.print = open.take().map(|s| s.print).unwrap_or_default();
                seen.insert(scene.path.clone());
                *made += usize::from(scene.state == "ready");
                project.done += 1;
                put(&mut project, scene);
                unsaved += 1;
                if unsaved >= 25 {
                    unsaved = 0;
                    write_list(cache, &project.scenes)?;
                }
            }
            "END" => ended = true,
            _ => {}
        }
    }
    let mut project = project();
    if let Some(mut child) = project.child.take() { let _ = child.wait(); }
    if ended {
        let before = project.scenes.len();
        project.scenes.retain(|path, _| seen.contains(path));
        if project.scenes.len() != before { project.version += 1; }
        write_list(cache, &project.scenes)?;
        return Ok(None);
    }
    write_list(cache, &project.scenes)?;
    if project.stop { return Err("Stopped; it goes on from here next time".into()); }
    let Some(mut scene) = open else {
        return Err("Godot could not read the project. Is it the version the project is made with?".into());
    };
    scene.state = "stops Godot".into();
    let path = scene.path.clone();
    put(&mut project, scene);
    Ok(Some(path))
}

fn put(project: &mut Project, scene: Scene) {
    project.changed.push(scene.path.clone());
    project.version += 1;
    project.scenes.insert(scene.path.clone(), scene);
}

/// Remove looks no scene uses any more.
fn tidy(cache: &Path) {
    let used: HashSet<String> = project().scenes.values().map(|s| s.file.clone()).collect();
    for file in std::fs::read_dir(cache).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        if name.ends_with(".glb") && !used.contains(&name) { let _ = std::fs::remove_file(file.path()); }
    }
}

/// The head of the browser while it shows the Godot project.
pub fn head(ui: &mut egui::Ui) {
    let (folder, running, checked) = { let p = project(); (p.folder.clone(), p.running, p.checked) };
    if folder.is_some() && !running && !checked { refresh(); }
    let mut problem = None;
    ui.horizontal_wrapped(|ui| {
        match &folder {
            Some(folder) => { ui.label(folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                .on_hover_text(folder.display().to_string()); }
            None => { ui.label("No Godot project chosen."); }
        }
        ui.add_enabled_ui(!running, |ui| {
            if ui.button("Choose project...").clicked()
                && let Some(file) = rfd::FileDialog::new().set_title("Choose the project.godot of your game")
                    .add_filter("Godot project", &["godot"]).pick_file() {
                problem = open(&file).err();
            }
            if ui.button("Godot program...").on_hover_text("Which Godot reads the scenes. Found by itself if one is running.").clicked()
                && let Some(file) = rfd::FileDialog::new().set_title("Choose the Godot program").pick_file() {
                let mut project = project();
                project.godot = Some(file);
                problem = remember(&project).err();
                project.checked = false;
            }
            if folder.is_some() && ui.button("Update").on_hover_text("Read scenes that changed since.").clicked() { refresh(); }
        });
    });
    let mut project = project();
    if let Some(problem) = problem { project.message = problem; }
    if project.running {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
        let mut halt = false;
        ui.horizontal(|ui| {
            halt = ui.small_button("Stop").clicked();
            if project.total == 0 { ui.spinner(); }
            else {
                ui.add(egui::ProgressBar::new(project.done as f32 / project.total as f32)
                    .text(format!("{} / {}", project.done, project.total)));
            }
        });
        if !project.now.is_empty() { ui.small(project.now.rsplit('/').next().unwrap_or_default()); }
        drop(project);
        if halt { stop(); }
    } else if !project.message.is_empty() {
        ui.small(&project.message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_script_says() {
        let line = r#"{"effects":0,"file":"a.glb","high":[1.0,2.0,3.0],"lights":2,"low":[0,0,0],"path":"res://A.tscn","solid":true,"state":"ready","uid":"uid://b"}"#;
        let list = parse_list(&format!("{line}\nbroken\n"));
        let scene = &list["res://A.tscn"];
        assert_eq!((scene.lights, scene.solid, scene.high[2]), (2, true, 3.0));
        assert!(listed(scene, false));
        assert_eq!(parse_list(&serde_json::to_string(scene).unwrap()), list);
        let effect = Scene { state: "effect".into(), ..Default::default() };
        assert!(!listed(&effect, false) && listed(&effect, true));
    }

    #[test]
    fn wildstar_files_refuse_scenes() {
        assert!(refuse([Some("Art\\Tree.m3"), None].into_iter()).is_ok());
        assert!(refuse([Some("res://A.tscn"), Some("a.m3")].into_iter()).unwrap_err().starts_with("1 objects"));
        // Letter case and slashes of a scene path matter to Godot.
        assert_eq!(crate::kit_links::key("res://World/A.tscn"), "res://World/A.tscn");
    }

    #[test]
    fn a_map_finds_its_project() {
        let folder = std::env::temp_dir().join("paraworld_map_project");
        let map = folder.join("World/Maps/One");
        std::fs::create_dir_all(&map).unwrap();
        std::fs::write(folder.join("project.godot"), "").unwrap();
        assert_eq!(around(&map), Some(folder.as_path()));
        std::fs::remove_file(folder.join("project.godot")).unwrap();
        assert_ne!(around(&map), Some(folder.as_path()));
    }

    #[test]
    fn a_project_keeps_its_folder() {
        if own_folder().is_none() { return; }
        assert_eq!(cache(Path::new(r"D:\Games\Mine")).unwrap().file_name().unwrap().to_str().unwrap().to_lowercase(),
            cache(Path::new("d:/games/mine")).unwrap().file_name().unwrap().to_str().unwrap());
    }
}
