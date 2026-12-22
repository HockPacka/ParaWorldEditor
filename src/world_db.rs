//! The world database of a NexusForever server. The editor connects by itself: neither
//! a database program nor a built server is needed, only the login. It comes from what
//! the user entered for this server, else from the server's own `WorldServer.json`.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mysql::prelude::Queryable;
use mysql::{Conn, OptsBuilder, Value};

/// How to reach a world database.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Login {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub database: String,
}

impl Default for Login {
    fn default() -> Self {
        Self { host: "127.0.0.1".into(), port: 3306, user: String::new(), password: String::new(),
            database: "nexus_forever_world".into() }
    }
}

/// The logins the user entered, by server folder. In the user's profile, never in the server.
fn logins_file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("ParaWorldEditor").join("world_database.json"))
}

fn logins() -> HashMap<String, Login> {
    logins_file().and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn key(folder: &Path) -> String {
    folder.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase()
}

impl Login {
    /// The login for the server in `folder`.
    pub fn find(folder: &Path) -> Result<Self, String> {
        if let Some(login) = logins().remove(&key(folder)) {
            return Ok(login);
        }
        let config = server_settings(folder).ok_or_else(||
            format!("No WorldServer.json in {}. Enter the login of the world database here.", folder.display()))?;
        let text = std::fs::read_to_string(&config).map_err(|e| format!("{}: {e}", config.display()))?;
        world_login(&text).ok_or_else(|| format!("{} has no world database. Enter its login here.", config.display()))
    }

    /// Use this login for the server in `folder` from now on.
    pub fn remember(&self, folder: &Path) -> Result<(), String> {
        let file = logins_file().ok_or("No folder for the settings")?;
        let mut all = logins();
        all.insert(key(folder), self.clone());
        std::fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
        std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))
    }

    fn connect(&self) -> Result<Conn, String> {
        let options = OptsBuilder::new().ip_or_hostname(Some(self.host.trim())).tcp_port(self.port)
            .user(Some(self.user.trim())).pass(Some(self.password.as_str())).db_name(Some(self.database.trim()))
            .prefer_socket(false)
            .tcp_connect_timeout(Some(Duration::from_secs(4)))
            .read_timeout(Some(Duration::from_secs(60)))
            .write_timeout(Some(Duration::from_secs(60)));
        Conn::new(options).map_err(|e| format!("World database {} on {}:{}: {e}", self.database, self.host, self.port))
    }

    /// Whether this is a world database that can be read.
    pub fn check(&self) -> Result<(), String> {
        self.query("select id from entity limit 1").map(drop)
    }

    /// The rows of all statements in `sql`, as text; NULL is empty.
    pub fn query(&self, sql: &str) -> Result<Vec<Vec<String>>, String> {
        rows(&mut self.connect()?, sql, |value| match value {
            Value::NULL => String::new(),
            Value::Bytes(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            other => other.as_sql(true),
        })
    }

    /// Write the rows of `tables` to `file`, as SQL that puts them back.
    pub fn dump(&self, tables: &[&str], file: &Path) -> Result<(), String> {
        let mut database = self.connect()?;
        // One moment for all tables.
        database.query_drop("set transaction isolation level repeatable read; start transaction with consistent snapshot")
            .map_err(|e| format!("Backup: {e}"))?;
        let mut text = String::from("SET FOREIGN_KEY_CHECKS=0;\n");
        for table in tables {
            text += &format!("DELETE FROM `{table}`;\n");
            let all = rows(&mut database, &format!("select * from `{table}`"), literal)?;
            for part in all.chunks(500) {
                let part: Vec<String> = part.iter().map(|row| format!("({})", row.join(","))).collect();
                text += &format!("INSERT INTO `{table}` VALUES\n{};\n", part.join(",\n"));
            }
        }
        text += "SET FOREIGN_KEY_CHECKS=1;\n";
        std::fs::write(file, text).map_err(|e| format!("Backup {}: {e}", file.display()))
    }
}

/// A value of a text result as SQL. Bytes that are no text are written in hex.
fn literal(value: Value) -> String {
    match value {
        Value::NULL => "NULL".into(),
        Value::Bytes(bytes) => match std::str::from_utf8(&bytes) {
            Ok(text) if !text.contains('\0') => format!("'{}'", text.replace('\\', "\\\\").replace('\'', "''")),
            _ => format!("x'{}'", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()),
        },
        other => other.as_sql(false),
    }
}

fn rows(database: &mut Conn, sql: &str, text: fn(Value) -> String) -> Result<Vec<Vec<String>>, String> {
    let failed = |e: mysql::Error| format!("World database: {e}");
    let mut result = database.query_iter(sql).map_err(failed)?;
    let mut all = Vec::new();
    while let Some(set) = result.iter() {
        for row in set {
            all.push(row.map_err(failed)?.unwrap().into_iter().map(text).collect());
        }
    }
    Ok(all)
}

/// `WorldServer.json` of a server folder: beside the server or in one of its
/// builds (`bin/<configuration>/<framework>`), the last one edited.
pub fn server_settings(folder: &Path) -> Option<PathBuf> {
    let inside = |folder: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
    };
    let mut places = vec![folder.to_owned()];
    for build in inside(&folder.join("bin")) {
        places.extend(inside(&build));
        places.push(build);
    }
    places.into_iter().map(|p| p.join("WorldServer.json")).filter(|p| p.is_file())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

/// The login in the server's settings, which may hold comments the JSON reader refuses.
fn world_login(json: &str) -> Option<Login> {
    let parsed: Option<serde_json::Value> = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok();
    let named = parsed.as_ref()
        .and_then(|v| v.pointer("/Database/World/ConnectionString")?.as_str())
        .and_then(connection);
    named.or_else(|| json.lines().filter(|l| l.contains("ConnectionString") && !l.trim_start().starts_with("//"))
        .filter_map(|line| connection(line.split('"').find(|p| p.contains(';'))?))
        .find(|login| login.database.contains("world")))
}

/// `server=...;port=...;user=...;password=...;database=...`
fn connection(text: &str) -> Option<Login> {
    let parts: HashMap<String, &str> = text.split(';').filter_map(|part| part.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim())).collect();
    let get = |names: &[&str]| names.iter().find_map(|n| parts.get(*n)).map(|v| v.to_string());
    Some(Login {
        host: get(&["server", "host", "data source"])?,
        port: get(&["port"]).and_then(|p| p.parse().ok()).unwrap_or(3306),
        user: get(&["user", "uid", "user id", "username"])?,
        password: get(&["password", "pwd"]).unwrap_or_default(),
        database: get(&["database", "initial catalog"])?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_settings_are_found_with_and_without_a_build() {
        let folder = std::env::temp_dir().join(format!("paraworld-server-{}", std::process::id()));
        let build = folder.join("bin/Release/net10.0");
        std::fs::create_dir_all(&build).unwrap();
        std::fs::write(folder.join("WorldServer.example.json"), "{}").unwrap();
        assert_eq!(server_settings(&folder), None, "the template is not a configuration");
        std::fs::write(build.join("WorldServer.json"), "{}").unwrap();
        assert_eq!(server_settings(&folder), Some(build.join("WorldServer.json")));
        assert_eq!(server_settings(&build), Some(build.join("WorldServer.json")));
        // Not built, or edited later: the one beside the server.
        let own = folder.join("WorldServer.json");
        std::fs::write(&own, "{}").unwrap();
        std::fs::File::options().write(true).open(&own).unwrap()
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(60)).unwrap();
        assert_eq!(server_settings(&folder), Some(own));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_world_login_is_read_from_the_server_settings() {
        let json = r#"{ "Database": {
            "Auth": { "ConnectionString": "server=a;user=u;database=nexus_forever_auth" },
            "World": { "ConnectionString": "Server=db.local;Port=3307;Uid=u;Pwd=p;Database=my_spawns" } } }"#;
        let login = world_login(json).unwrap();
        assert_eq!((login.host.as_str(), login.port, login.user.as_str()), ("db.local", 3307, "u"));
        assert_eq!((login.password.as_str(), login.database.as_str()), ("p", "my_spawns"));
        // With comments it is no JSON for the reader, but still the server's file.
        let commented = r#"{ // settings
            "Auth": { "ConnectionString": "server=a;user=u;database=nexus_forever_auth" },
            "World": { "ConnectionString": "server=b;user=u;password=p;database=nexus_forever_world" },"#;
        assert_eq!(world_login(commented).unwrap().host, "b");
    }

    #[test]
    fn a_backup_quotes_its_values() {
        assert_eq!(literal(Value::Bytes(b"it's \\ 5".to_vec())), "'it''s \\\\ 5'");
        assert_eq!(literal(Value::Bytes(vec![0xff, 0])), "x'ff00'");
        assert_eq!(literal(Value::NULL), "NULL");
    }

    /// `cargo test world_backup -- --ignored`, with the database running. Only reads.
    #[test]
    #[ignore]
    fn world_backup_of_the_real_database_holds_every_row() {
        let login = Login::find(&crate::debug_client::server_folder().unwrap()).unwrap();
        let file = std::env::temp_dir().join(format!("paraworld-backup-{}.sql", std::process::id()));
        login.dump(&["entity_vendor", "entity_spline"], &file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let count = &login.query("select (select count(*) from entity_vendor)+(select count(*) from entity_spline)")
            .unwrap()[0][0];
        assert_eq!(text.lines().filter(|l| l.starts_with('(')).count().to_string(), *count);
        println!("{count} rows");
    }
}
