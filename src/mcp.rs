//! A server for the Model Context Protocol, so that an AI client can use the editor.
//! It is off until the user switches it on, listens only on this computer and answers
//! plain HTTP posts ("Streamable HTTP" without streams or sessions). The tools
//! themselves are in `mcp_tools` and run on the editor's own thread, between two frames.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy_egui::egui;
use serde_json::{Value, json};

pub const PORT: u16 = 4517;
/// The protocol versions that begin with `initialize`, the newest first.
const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const MOST_BODY: usize = 4 * 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(60);

/// The content blocks of an answer, or what went wrong.
pub type Answer = Result<Vec<Value>, String>;

/// A tool call for the editor.
pub struct Job {
    pub tool: String,
    pub args: Value,
    pub reply: Sender<Answer>,
    /// The client has given up; the call must not happen any more.
    pub dropped: Arc<AtomicBool>,
}

struct Running {
    port: u16,
    stop: Arc<AtomicBool>,
    jobs: Mutex<Receiver<Job>>,
}

impl Drop for Running {
    fn drop(&mut self) { self.stop.store(true, Ordering::SeqCst); }
}

/// The server as part of the editor's state.
#[derive(Default)]
pub struct Host {
    running: Option<Running>,
    error: Option<String>,
    started: bool,
    /// Calls that wait for something to be loaded or saved.
    pub waiting: Vec<crate::mcp_tools::Waiting>,
    /// Ground copied by the client, by name.
    pub copies: crate::mcp_tools::ground::Copies,
    pub arrived: crate::mcp_tools::originals::Arrived,
    pub known: crate::mcp_tools::look::Known,
    /// Ground the client protected, as 2 m points.
    pub protected: std::collections::HashSet<(i32, i32)>,
    /// Name for the undo step of a call that was answered later.
    pub label: Option<&'static str>,
    /// What was called last, for the menu.
    pub last: String,
}

fn setting() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|b| std::path::PathBuf::from(b).join("ParaWorldEditor").join("mcp.txt"))
}

impl Host {
    /// Start with the editor if it was on the last time. PARAWORLD_MCP=<port> starts it for tests.
    pub fn resume(&mut self) {
        if std::mem::replace(&mut self.started, true) { return; }
        if let Some(port) = std::env::var("PARAWORLD_MCP").ok().and_then(|p| p.parse().ok()) {
            self.start(port);
        } else if setting().and_then(|f| std::fs::read_to_string(f).ok()).is_some_and(|t| t.trim() == "on") {
            self.start(PORT);
        }
    }

    fn start(&mut self, port: u16) {
        self.error = None;
        match serve(port) {
            Ok(running) => self.running = Some(running),
            Err(error) => self.error = Some(format!("Port {port}: {error}. Is a second editor open?")),
        }
    }

    pub fn next(&self) -> Option<Job> {
        let jobs = self.running.as_ref()?.jobs.lock().ok()?;
        std::iter::from_fn(|| jobs.try_recv().ok()).find(|job| !job.dropped.load(Ordering::SeqCst))
    }

    pub fn menu(&mut self, ui: &mut egui::Ui) {
        let mut on = self.running.is_some();
        if ui.checkbox(&mut on, "Let an AI client use the editor (MCP)").changed() {
            if on { self.start(PORT); } else { self.running = None; self.waiting.clear(); }
            if let Some(file) = setting() {
                let _ = std::fs::create_dir_all(file.parent().unwrap_or(&file));
                let _ = std::fs::write(file, if self.running.is_some() { "on" } else { "off" });
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::DARK_RED, error);
        }
        let Some(port) = self.running.as_ref().map(|r| r.port) else {
            ui.small("Off. Nothing is reachable.");
            return;
        };
        let address = format!("http://127.0.0.1:{port}/mcp");
        ui.monospace(&address);
        if ui.button("Copy command for Claude Code").clicked() {
            ui.ctx().copy_text(format!("claude mcp add --transport http paraworld {address}"));
        }
        if ui.button("Copy JSON for other clients").clicked() {
            ui.ctx().copy_text(serde_json::to_string_pretty(
                &json!({"mcpServers": {"paraworld": {"type": "http", "url": address}}})).unwrap_or_default());
        }
        ui.small("Only programs on this computer can connect. Every one of them can then edit, save and change NPCs.");
        if !self.last.is_empty() { ui.small(format!("Last: {}", self.last)); }
    }
}

fn serve(port: u16) -> std::io::Result<Running> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let (jobs, receiver) = channel();
    let stopped = stop.clone();
    std::thread::spawn(move || while !stopped.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let jobs = jobs.clone();
                std::thread::spawn(move || { let _ = connection(stream, &jobs); });
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    });
    Ok(Running { port, stop, jobs: Mutex::new(receiver) })
}

#[derive(Default)]
struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|h| h.0 == name).map(|h| h.1.as_str())
    }
}

fn read_request(stream: &mut impl BufRead) -> Result<Request, (u16, &'static str)> {
    const BAD: (u16, &str) = (400, "Not a valid HTTP request");
    let mut head = stream.take(64 * 1024);
    let mut line = String::new();
    head.read_line(&mut line).map_err(|_| BAD)?;
    let mut words = line.split_whitespace();
    let mut request = Request { method: words.next().ok_or(BAD)?.into(), path: words.next().ok_or(BAD)?.into(),
        ..Default::default() };
    loop {
        line.clear();
        if head.read_line(&mut line).map_err(|_| BAD)? == 0 { return Err(BAD); }
        if line.trim().is_empty() { break; }
        let (name, value) = line.split_once(':').ok_or(BAD)?;
        request.headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    if request.header("transfer-encoding").is_some() { return Err((411, "Send a Content-Length")); }
    let length = match request.header("content-length") {
        Some(length) => length.parse::<usize>().map_err(|_| BAD)?,
        None => 0,
    };
    if length > MOST_BODY { return Err((413, "Too large")); }
    let stream = head.into_inner();
    request.body = vec![0; length];
    stream.read_exact(&mut request.body).map_err(|_| BAD)?;
    Ok(request)
}

/// Whether a `Host` or the host of an `Origin` is this computer. A web page that points
/// its own name at 127.0.0.1 still sends that name here.
fn is_local(host: &str) -> bool {
    let name = host.rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(host, |h| h.0);
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|n| name.eq_ignore_ascii_case(n))
}

fn refusal(request: &Request) -> Option<(u16, &'static str)> {
    if !request.header("host").is_some_and(is_local)
        || request.header("origin").is_some_and(|o| !o.split_once("://").is_some_and(|(_, host)| is_local(host))) {
        return Some((403, "Only programs on this computer may connect"));
    }
    if request.path.split('?').next() != Some("/mcp") { return Some((404, "The address is /mcp")); }
    if request.method != "POST" { return Some((405, "Only POST")); }
    if !request.header("content-type").is_some_and(|t| t.to_ascii_lowercase().starts_with("application/json")) {
        return Some((415, "Send application/json"));
    }
    if request.header("mcp-protocol-version").is_some_and(|v| !VERSIONS.contains(&v)) {
        // Plain text: newer clients then fall back to `initialize`.
        return Some((400, "Unsupported protocol version, use initialize"));
    }
    None
}

fn connection(stream: TcpStream, jobs: &Sender<Job>) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    stream.set_write_timeout(Some(Duration::from_secs(20)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let request = read_request(&mut reader);
    let (status, kind, body) = match request.and_then(|r| refusal(&r).map_or(Ok(r), Err)) {
        Err((status, text)) => (status, "text/plain", text.to_owned()),
        Ok(request) => match answer(&request.body, &|tool, args| call(jobs, tool, args)) {
            Some(value) => (200, "application/json", value.to_string()),
            None => (202, "text/plain", String::new()),
        },
    };
    let mut stream = stream;
    let reason = match status { 200 => "OK", 202 => "Accepted", 400 => "Bad Request", 403 => "Forbidden",
        404 => "Not Found", 405 => "Method Not Allowed", _ => "Refused" };
    let allow = if status == 405 { "Allow: POST\r\n" } else { "" };
    write!(stream, "HTTP/1.1 {status} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{allow}\
        Connection: close\r\n\r\n", body.len())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

/// Hand a call to the editor and wait for what it says.
fn call(jobs: &Sender<Job>, tool: &str, args: Value) -> Answer {
    let (reply, answer) = channel();
    let dropped = Arc::new(AtomicBool::new(false));
    jobs.send(Job { tool: tool.into(), args, reply, dropped: dropped.clone() })
        .map_err(|_| "The editor is closing".to_owned())?;
    answer.recv_timeout(PATIENCE).unwrap_or_else(|_| {
        dropped.store(true, Ordering::SeqCst);
        Err("The editor did not answer in time. Its window may be minimised or show a file dialog.".into())
    })
}

/// The JSON-RPC answer to a message, `None` for a notification.
fn answer(body: &[u8], call: &dyn Fn(&str, Value) -> Answer) -> Option<Value> {
    let failed = |id: &Value, code: i32, text: &str|
        Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": text}}));
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return failed(&Value::Null, -32700, "Not JSON");
    };
    let Some(method) = message["method"].as_str() else {
        // An answer to a question the editor never asks.
        if message.get("result").is_some() || message.get("error").is_some() { return None; }
        return failed(&Value::Null, -32600, "Not a single JSON-RPC message");
    };
    let id = message.get("id")?;
    let result = match method {
        "initialize" => {
            let wanted = message["params"]["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS.iter().find(|v| **v == wanted).unwrap_or(&VERSIONS[0]);
            json!({"protocolVersion": version, "capabilities": {"tools": {}},
                "serverInfo": {"name": "paraworld-editor", "title": "ParaWorld Editor", "version": env!("CARGO_PKG_VERSION")},
                "instructions": crate::mcp_tools::INSTRUCTIONS})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": crate::mcp_tools::list()}),
        "tools/call" => {
            let name = message["params"]["name"].as_str().unwrap_or_default();
            if !crate::mcp_tools::list().iter().any(|t| t["name"] == name) {
                return failed(id, -32602, &format!("Unknown tool: {name}"));
            }
            let args = message["params"].get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call(name, args) {
                Ok(content) => json!({"content": content, "isError": false}),
                Err(error) => json!({"content": [{"type": "text", "text": error}], "isError": true}),
            }
        }
        _ => return failed(id, -32601, "Method not found"),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(port: u16, extra: &str, body: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(stream, "POST /mcp HTTP/1.1\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        text
    }

    const LOCAL: &str = "Host: 127.0.0.1:4517\r\nContent-Type: application/json\r\n";

    #[test]
    fn a_client_connects_lists_and_calls() {
        let server = serve(0).unwrap();
        let ask = |body: Value| -> Value {
            let text = post(server.port, LOCAL, &body.to_string());
            assert!(text.starts_with("HTTP/1.1 200"), "{text}");
            serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap()
        };
        let hello = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}));
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
        let note = post(server.port, LOCAL, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        assert!(note.starts_with("HTTP/1.1 202"), "{note}");
        let tools = ask(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
        assert!(tools["result"]["tools"].as_array().unwrap().len() > 10);
        assert_eq!(ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "x"}}))["error"]["code"], -32602);

        std::thread::scope(|scope| {
            scope.spawn(|| {
                let job = server.jobs.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
                assert_eq!((job.tool.as_str(), &job.args["query"]), ("list_zones", &json!("east")));
                job.reply.send(Err("no client".into())).unwrap();
            });
            let result = ask(json!({"jsonrpc": "2.0", "id": "a", "method": "tools/call",
                "params": {"name": "list_zones", "arguments": {"query": "east"}}}));
            assert_eq!(result["id"], "a");
            assert_eq!(result["result"], json!({"content": [{"type": "text", "text": "no client"}], "isError": true}));
        });
    }

    #[test]
    fn web_pages_and_other_names_are_refused() {
        let server = serve(0).unwrap();
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let status = |extra: &str| post(server.port, extra, body)[9..12].to_owned();
        assert_eq!(status(LOCAL), "200");
        assert_eq!(status(&format!("{LOCAL}Origin: http://localhost:6274\r\n")), "200");
        assert_eq!(status(&format!("{LOCAL}Origin: https://evil.example\r\n")), "403");
        assert_eq!(status(&format!("{LOCAL}Origin: null\r\n")), "403");
        assert_eq!(status("Host: evil.example:4517\r\nContent-Type: application/json\r\n"), "403");
        assert_eq!(status("Host: localhost.evil.example\r\nContent-Type: application/json\r\n"), "403");
        assert_eq!(status("Host: localhost\r\nContent-Type: text/plain\r\n"), "415");
        assert_eq!(status(&format!("{LOCAL}MCP-Protocol-Version: 2026-07-28\r\n")), "400");
    }
}
