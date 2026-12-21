//! The game folder the editor saves into: a private client copy whose loose
//! `Art/`, `Map/`, ... folders are packed when it starts (`tools/ws_mods.py`).
use std::path::{Path, PathBuf};

/// Remembers the chosen folder between runs.
const SETTING: &str = "paraworld_game_folder.txt";

/// The repository holding `tools/ws_mods.py`, found upwards from the editor.
pub(crate) fn repository() -> Option<PathBuf> {
    std::env::current_exe().ok()?.ancestors()
        .find(|p| p.join("tools").join("ws_mods.py").is_file())
        .map(Path::to_path_buf)
}

pub(crate) fn is_client(folder: &Path) -> bool {
    folder.join("Patch").join("ClientData.archive").is_file()
}

/// The chosen game folder, by default the repository's `WildStarDebug`.
pub fn folder() -> Option<PathBuf> {
    let repository = repository()?;
    let chosen = std::fs::read_to_string(repository.join(SETTING)).ok()
        .map(|text| PathBuf::from(text.trim()));
    chosen.filter(|p| is_client(p))
        .or_else(|| Some(repository.join("WildStarDebug")).filter(|p| is_client(p)))
}

/// Ask for another game folder. Returns a text for the status line.
pub fn choose() -> Option<String> {
    let mut picker = rfd::FileDialog::new().set_title("Choose the WildStar game folder to save into");
    if let Some(current) = folder() {
        picker = picker.set_directory(current);
    }
    let chosen = picker.pick_folder()?;
    if !is_client(&chosen) {
        return Some("Not a game folder: Patch\\ClientData.archive is missing".into());
    }
    let written = repository().map(|r| std::fs::write(r.join(SETTING), chosen.to_string_lossy().as_bytes()));
    Some(match written {
        Some(Ok(())) => format!("Game folder: {}", chosen.display()),
        _ => "Could not remember the game folder".into(),
    })
}

/// The folder of the user's own WildStar client, if one was chosen (only read; the game copy is made from it).
pub fn original_folder() -> Option<PathBuf> {
    let text = std::fs::read_to_string(repository()?.join("paraworld_original_client.txt")).ok()?;
    Some(PathBuf::from(text.trim())).filter(|p| is_client(p))
}

/// Remember `chosen` as the user's own WildStar client. Returns a text for the status line.
pub fn remember_original(chosen: &Path) -> String {
    if !is_client(chosen) {
        return "Not a WildStar folder: Patch\\ClientData.archive is missing".into();
    }
    // The game copy is written to; it must never be taken for the untouched client.
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    if folder().is_some_and(|game| same(&game, chosen)) || chosen.join("mods_state.json").is_file() {
        return "That is your game copy, not your own WildStar client. Choose the folder of your original installation.".into();
    }
    let written = repository().map(|r| std::fs::write(r.join("paraworld_original_client.txt"), chosen.to_string_lossy().as_bytes()));
    match written {
        Some(Ok(())) => format!("Your WildStar client: {}", chosen.display()),
        _ => "Could not remember the client folder".into(),
    }
}

/// Ask for the folder of the user's own WildStar client. Returns the status text and, when the folder is
/// a usable client, the folder itself (the editor then also reads its assets from there: one choice, not two).
pub fn choose_original() -> Option<(String, Option<PathBuf>)> {
    let chosen = rfd::FileDialog::new().set_title("Choose your WildStar folder (it holds Patch\\ClientData.archive)").pick_folder()?;
    let text = remember_original(&chosen);
    let accepted = text.starts_with("Your WildStar client");
    Some((text, Some(chosen).filter(|_| accepted)))
}

/// `<game>/Map/<map>` for an AREA that lies in a map folder.
pub fn mods_folder(source: &Path) -> Option<PathBuf> {
    let map = source.parent()?;
    if !map.parent()?.file_name()?.eq_ignore_ascii_case("Map") {
        return None;
    }
    let target = folder()?.join("Map").join(map.file_name()?);
    std::fs::create_dir_all(&target).ok()?;
    Some(target)
}

/// Whether `file` is a loose file of the game folder, which saving may replace.
pub fn is_mod(file: &Path) -> bool {
    folder().is_some_and(|game| file.starts_with(game.join("Map")))
}

// ---- The server the editor hands its data to (same rules as tools/server_config.py) ----

const SERVER_CONFIG: &str = "paraworld_server.json";

/// Value of a string key in the small config file (no JSON library for two keys).
fn json_string(text: &str, key: &str) -> Option<String> {
    let at = text.find(&format!("\"{key}\""))?;
    let rest = &text[at + key.len() + 2..];
    let rest = rest[rest.find(':')? + 1..].trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            c => out.push(c),
        }
    }
    None
}

/// "nexusforever", "bezgelor" or "unknown", guessed from what lies in the folder.
pub fn server_kind_of(folder: &Path) -> &'static str {
    if folder.join("mix.exs").is_file() || folder.join("apps").is_dir() {
        "bezgelor"
    } else if folder.join("bin").is_dir() || folder.join("tbl").is_dir() {
        "nexusforever"
    } else {
        "unknown"
    }
}

/// The server folder: PARAWORLD_SERVER, else `paraworld_server.json`, else the bundled NexusForever.
pub fn server_folder() -> Option<PathBuf> {
    let repository = repository()?;
    if let Some(env) = std::env::var_os("PARAWORLD_SERVER") {
        return Some(PathBuf::from(env));
    }
    std::fs::read_to_string(repository.join(SERVER_CONFIG)).ok()
        .and_then(|text| json_string(&text, "folder"))
        .map(PathBuf::from)
        .map(|folder| { let inner = folder.join("Source").join("NexusForever.WorldServer"); if inner.is_dir() { inner } else { folder } })
        .or_else(|| Some(repository.join("NexusForever").join("Source").join("NexusForever.WorldServer")))
}

/// One line for the settings: which server, and whether the tools can feed it.
pub fn server_summary() -> String {
    let Some(folder) = server_folder() else { return "Server: repository not found".into() };
    if !folder.is_dir() {
        return format!("Server folder not found: {}", folder.display());
    }
    match server_kind_of(&folder) {
        "nexusforever" => format!("NexusForever: {} (tables and maps are handed over on every save; restart it afterwards)", folder.display()),
        "bezgelor" => format!("Bezgelor: {} (JSON tables and terrain files go to its data folders on every save; restart it afterwards)", folder.display()),
        _ => format!("Not recognised as NexusForever or Bezgelor: {}", folder.display()),
    }
}

/// Ask for the server folder and remember it in `paraworld_server.json`.
pub fn choose_server() -> Option<String> {
    let mut picker = rfd::FileDialog::new().set_title("Choose the private server folder (NexusForever or Bezgelor)");
    if let Some(current) = server_folder().filter(|p| p.is_dir()) {
        picker = picker.set_directory(current);
    }
    let mut chosen = picker.pick_folder()?;
    // The folder of the whole NexusForever checkout is as good as its world server folder.
    let inner = chosen.join("Source").join("NexusForever.WorldServer");
    if inner.is_dir() { chosen = inner; }
    let kind = server_kind_of(&chosen);
    let text = format!("{{\"kind\": \"{kind}\", \"folder\": \"{}\"}}\n", chosen.to_string_lossy().replace('\\', "/"));
    let written = repository().map(|r| std::fs::write(r.join(SERVER_CONFIG), text));
    Some(match written {
        Some(Ok(())) => server_summary(),
        _ => "Could not remember the server folder".into(),
    })
}

#[cfg(test)]
mod server_tests {
    use super::*;
    #[test]
    fn the_config_file_is_read_back() {
        let text = "{\"kind\": \"nexusforever\", \"folder\": \"D:/a b/Server\"}\n";
        assert_eq!(json_string(text, "folder").as_deref(), Some("D:/a b/Server"));
        assert_eq!(json_string(text, "kind").as_deref(), Some("nexusforever"));
        assert_eq!(json_string(text, "none"), None);
    }
}
