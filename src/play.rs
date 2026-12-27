//! The "Play" button: with the game running it teleports the character to the
//! view, otherwise it starts servers and client (`tools/play.ps1`).
use std::process::Command;

/// No console window for helper programs.
const HIDDEN: u32 = 0x0800_0000;
const OWN_CONSOLE: u32 = 0x0000_0010;

pub fn game_is_running() -> bool {
    let mut command = Command::new("tasklist");
    command.args(["/FI", "IMAGENAME eq WildStar64.exe", "/NH"]);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, HIDDEN);
    command.output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("WildStar64"))
}

/// The chat line a player types to stand at `position` (whole metres, so every server
/// culture reads it) on `world`, or in the world they are in.
pub fn teleport_line(position: [f32; 3], world: Option<u32>) -> String {
    let [x, y, z] = position.map(|v| v.round() as i32);
    match world {
        Some(world) => format!("!teleport coordinates {x} {y} {z} {world}"),
        None => format!("!teleport coordinates {x} {y} {z}"),
    }
}

/// Type `line` into the chat of the running game (`tools/send_game_chat.ps1`).
pub fn send_chat(line: &str) -> Result<String, String> {
    let repository = crate::debug_client::repository().ok_or("Repository folder not found")?;
    let mut command = Command::new("powershell.exe");
    command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(repository.join("tools").join("send_game_chat.ps1"))
        .arg("-Text").arg(line);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, HIDDEN);
    let output = command.output().map_err(|e| format!("Teleport: {e}"))?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if output.status.success() { Ok(text) } else { Err(if text.is_empty() { "Teleport failed".into() } else { text }) }
}

/// What the last background sync said, once it is done.
static SYNC: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static SYNCING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static SYNCS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Whether a background sync runs, and how many have ended.
pub fn syncing() -> bool { SYNCING.load(std::sync::atomic::Ordering::SeqCst) }
pub fn syncs() -> usize { SYNCS.load(std::sync::atomic::Ordering::SeqCst) }

/// After a save: new maps become worlds, terrain and tables go to the server, and the
/// client archive is packed (not while the game runs; Play does it then). Runs in the
/// background; `sync_result` tells how it went.
pub fn sync_in_background() {
    use std::sync::atomic::Ordering;
    let (Some(repository), Some(game)) = (crate::debug_client::repository(), crate::debug_client::folder()) else { return };
    if SYNCING.swap(true, Ordering::SeqCst) { return; }
    let running = game_is_running();
    std::thread::spawn(move || {
        let mut command = Command::new("python");
        command.arg(repository.join("tools").join("server_sync.py")).arg("--client").arg(&game);
        if running { command.arg("--no-pack"); }
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, HIDDEN);
        let text = match command.output() {
            Ok(out) => {
                let said = String::from_utf8_lossy(&out.stdout);
                let error = String::from_utf8_lossy(&out.stderr);
                if out.status.success() {
                    let restart = said.contains("restart the world server");
                    let mut text = String::from("Client and server files are up to date");
                    if running { text.push_str(" (client archive follows at the next Play)"); }
                    if restart {
                        RESTART_NEEDED.store(true, std::sync::atomic::Ordering::SeqCst);
                        text.push_str(" | restart the world server (Server menu)");
                    }
                    if said.lines().any(|l| l.contains("not a known server")) {
                        text.push_str(" | the server kind is not wired up, see paraworld_server.json");
                    }
                    text
                } else {
                    format!("Sync to client and server FAILED: {}", error.lines().last().unwrap_or("see tools/server_sync.py"))
                }
            }
            Err(e) => format!("Sync not started (python?): {e}"),
        };
        *SYNC.lock().unwrap() = Some(text);
        SYNCS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        SYNCING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}

/// A save changed tables or terrain the running world server has not read yet.
static RESTART_NEEDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static RESTARTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static RESTART: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn restart_needed() -> bool { RESTART_NEEDED.load(std::sync::atomic::Ordering::SeqCst) }
pub fn restarting() -> bool { RESTARTING.load(std::sync::atomic::Ordering::SeqCst) }

/// Restart only the world server (`tools/restart_world_server.ps1`); the game logs in again.
pub fn restart_world_server() {
    use std::sync::atomic::Ordering;
    let Some(repository) = crate::debug_client::repository() else { return };
    if RESTARTING.swap(true, Ordering::SeqCst) { return; }
    std::thread::spawn(move || {
        // NexusForever: only its world server; Bezgelor: tools/bezgelor_server.py (tools/restart_server.py decides).
        let mut command = crate::setup::python();
        command.arg(repository.join("tools").join("restart_server.py")).current_dir(&repository);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, HIDDEN);
        let text = match command.output() {
            Ok(out) if out.status.success() => {
                RESTART_NEEDED.store(false, Ordering::SeqCst);
                "World server restarted: tables and maps are loaded; log in again in the game".to_string()
            }
            Ok(out) => {
                let said = String::from_utf8_lossy(&out.stderr);
                format!("The server was not restarted: {}", said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("see tools/restart_server.py"))
            }
            Err(e) => format!("World server restart not started: {e}"),
        };
        *RESTART.lock().unwrap() = Some(text);
        RESTARTING.store(false, Ordering::SeqCst);
    });
}

/// One line of the check report: level (OK, WARN, FAIL), place, text.
pub type CheckLine = (String, String, String);
static CHECKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CHECK: std::sync::Mutex<Option<Vec<CheckLine>>> = std::sync::Mutex::new(None);

pub fn checking() -> bool { CHECKING.load(std::sync::atomic::Ordering::SeqCst) }

/// Parse the tab separated lines of `tools/check_sync.py --tsv`.
pub fn parse_check(text: &str) -> Vec<CheckLine> {
    text.lines().filter_map(|line| {
        let mut parts = line.splitn(3, '\t');
        let (level, place, text) = (parts.next()?, parts.next()?, parts.next()?);
        matches!(level, "OK" | "WARN" | "FAIL").then(|| (level.to_string(), place.to_string(), text.to_string()))
    }).collect()
}

/// Compare client files and server (`tools/check_sync.py`); `check_result` has the report.
pub fn check_in_background() {
    use std::sync::atomic::Ordering;
    let (Some(repository), Some(game)) = (crate::debug_client::repository(), crate::debug_client::folder()) else { return };
    if CHECKING.swap(true, Ordering::SeqCst) { return; }
    std::thread::spawn(move || {
        let mut command = Command::new("python");
        command.arg(repository.join("tools").join("check_sync.py")).arg("--client").arg(&game).arg("--tsv");
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, HIDDEN);
        let report = match command.output() {
            Ok(out) => {
                let lines = parse_check(&String::from_utf8_lossy(&out.stdout));
                if lines.is_empty() {
                    let error = String::from_utf8_lossy(&out.stderr);
                    vec![("FAIL".into(), "Check".into(),
                        format!("The check gave no report: {}", error.lines().last().unwrap_or("see tools/check_sync.py")))]
                } else { lines }
            }
            Err(e) => vec![("FAIL".into(), "Check".into(), format!("The check did not start (python?): {e}"))],
        };
        *CHECK.lock().unwrap() = Some(report);
        CHECKING.store(false, Ordering::SeqCst);
    });
}

pub fn check_result() -> Option<Vec<CheckLine>> {
    CHECK.lock().ok()?.take()
}

pub fn restart_result() -> Option<String> {
    RESTART.lock().ok()?.take()
}

pub fn sync_result() -> Option<String> {
    SYNC.lock().ok()?.take()
}

/// Start servers and client in a console of their own.
pub fn start() -> Result<String, String> {
    let repository = crate::debug_client::repository().ok_or("Repository folder not found")?;
    let game = crate::debug_client::folder().ok_or("No game folder (File > Game folder)")?;
    let mut command = Command::new("powershell.exe");
    command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(repository.join("tools").join("play.ps1"))
        .arg("-Game").arg(game);
    // play.ps1 starts and restarts Bezgelor through tools/bezgelor_server.py.
    if crate::debug_client::server_folder().is_some_and(|f| crate::debug_client::server_kind_of(&f) == "bezgelor") {
        command.arg("-OwnServer");
    }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, OWN_CONSOLE);
    command.spawn().map_err(|e| format!("Play: {e}"))?;
    // play.ps1 restarts the world server itself when something changed.
    RESTART_NEEDED.store(false, std::sync::atomic::Ordering::SeqCst);
    Ok("Starting servers and game, see the new console window".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_report_is_read_line_by_line() {
        let lines = parse_check("OK\tTest\t9 tiles\nWARN\tServer\trestart it\nnoise\nFAIL\tMyMap\ta\tb\n");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], ("WARN".to_string(), "Server".to_string(), "restart it".to_string()));
        assert_eq!(lines[2].2, "a\tb");
    }
    #[test]
    fn the_chat_line_uses_whole_metres_and_the_world_when_known() {
        assert_eq!(teleport_line([197.6, -969.4, 366.5], Some(191)), "!teleport coordinates 198 -969 367 191");
        assert_eq!(teleport_line([-0.4, 5.0, 2.0], None), "!teleport coordinates 0 5 2");
    }
}
