//! First-run setup: which of the things the editor needs are ready (your WildStar client, the game
//! copy it saves into, the private server and its data), and the long jobs behind the buttons.
//! The work is done by `tools/paraworld_setup.py`; this module only runs it in the background.
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// No console window for helper programs.
const HIDDEN: u32 = 0x0800_0000;

/// One step of the check list.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// "OK", "TODO" or "WARN".
    pub state: String,
    pub key: String,
    pub title: String,
    pub detail: String,
}

static STEPS: Mutex<Vec<Step>> = Mutex::new(Vec::new());
static CHECKING: AtomicBool = AtomicBool::new(false);
static ASKED: AtomicBool = AtomicBool::new(false);
static JOB: Mutex<Option<String>> = Mutex::new(None);
static LOG: Mutex<String> = Mutex::new(String::new());

pub fn parse_steps(text: &str) -> Vec<Step> {
    text.lines().filter_map(|line| {
        let mut parts = line.splitn(4, '\t');
        let (state, key, title, detail) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        matches!(state, "OK" | "TODO" | "WARN").then(|| Step {
            state: state.into(), key: key.into(), title: title.into(), detail: detail.into(),
        })
    }).collect()
}

/// `python`, or the Windows launcher `py` when there is no `python` on the path.
pub(crate) fn python() -> Command {
    let works = |name: &str| {
        let mut probe = Command::new(name);
        probe.arg("--version").stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut probe, HIDDEN);
        probe.status().is_ok_and(|s| s.success())
    };
    let name = if works("python") { "python" } else if works("py") { "py" } else { "python" };
    let mut command = Command::new(name);
    if name == "py" { command.arg("-3"); }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, HIDDEN);
    command
}

fn tool(command: &str) -> Option<Command> {
    let repository = crate::debug_client::repository()?;
    let mut run = python();
    run.arg(repository.join("tools").join("paraworld_setup.py")).arg(command).current_dir(repository);
    Some(run)
}

/// Run the check in the background; `steps` has the report afterwards.
pub fn refresh() {
    if CHECKING.swap(true, Ordering::SeqCst) { return; }
    ASKED.store(true, Ordering::SeqCst);
    std::thread::spawn(|| {
        let report = match tool("check").map(|mut c| c.output()) {
            Some(Ok(out)) => {
                let steps = parse_steps(&String::from_utf8_lossy(&out.stdout));
                if steps.is_empty() {
                    vec![Step { state: "TODO".into(), key: "python".into(), title: "Python".into(),
                        detail: format!("The setup check did not run: {}", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("python?")) }]
                } else { steps }
            }
            Some(Err(_)) => vec![Step { state: "TODO".into(), key: "python".into(), title: "Python".into(),
                detail: "Python 3.8 or newer is needed (python.org). Install it and press Check again.".into() }],
            None => vec![Step { state: "TODO".into(), key: "tools".into(), title: "Tools".into(),
                detail: "The tools folder (tools/ws_mods.py) is not next to the editor.".into() }],
        };
        *STEPS.lock().unwrap() = report;
        CHECKING.store(false, Ordering::SeqCst);
    });
}

/// Whether the check ever started this run.
pub fn asked() -> bool { ASKED.load(Ordering::SeqCst) }
pub fn checking() -> bool { CHECKING.load(Ordering::SeqCst) }
pub fn steps() -> Vec<Step> { STEPS.lock().map(|s| s.clone()).unwrap_or_default() }
pub fn needs_attention() -> bool { steps().iter().any(|s| s.state == "TODO") }

/// The job that runs now (its title), if any.
pub fn job() -> Option<String> { JOB.lock().ok()?.clone() }
/// The last line the job printed.
pub fn log() -> String { LOG.lock().map(|l| l.clone()).unwrap_or_default() }

/// Start a long job of the setup tool (`copy`, `bezgelor-data`) in the background; its output goes to `log`.
pub fn start_job(command: &'static str, title: &str) {
    {
        let mut job = JOB.lock().unwrap();
        if job.is_some() { return; }
        *job = Some(title.to_string());
    }
    *LOG.lock().unwrap() = String::new();
    let title = title.to_string();
    std::thread::spawn(move || {
        let outcome = match tool(command) {
            Some(mut run) => {
                run.stdout(Stdio::piped()).stderr(Stdio::piped());
                match run.spawn() {
                    Ok(mut child) => {
                        let out = child.stdout.take();
                        if let Some(out) = out {
                            use std::io::{BufRead, BufReader};
                            for line in BufReader::new(out).lines().map_while(Result::ok) {
                                if !line.trim().is_empty() { *LOG.lock().unwrap() = line; }
                            }
                        }
                        let mut error = String::new();
                        if let Some(mut err) = child.stderr.take() {
                            use std::io::Read;
                            let _ = err.read_to_string(&mut error);
                        }
                        match child.wait() {
                            Ok(status) if status.success() => format!("{title}: done"),
                            _ => format!("{title} FAILED: {}", error.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("see the tool output")),
                        }
                    }
                    Err(e) => format!("{title} did not start: {e}"),
                }
            }
            None => format!("{title}: tools folder not found"),
        };
        *LOG.lock().unwrap() = outcome;
        *JOB.lock().unwrap() = None;
        CHECKING.store(false, Ordering::SeqCst);
        refresh();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_report_is_read() {
        let steps = parse_steps("OK\tgame\tGame copy\tD:/a b\nTODO\toriginal\tClient\tChoose it\nnoise\nWARN\tx\ty\n");
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[1].key, "original");
        assert_eq!(steps[0].detail, "D:/a b");
    }
}
