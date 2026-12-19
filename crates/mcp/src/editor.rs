//! Talking to the editor: JSON-RPC calls, screenshots, launching.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::http::{Endpoint, HttpError, post_json};

pub const DEFAULT_URL: &str = "http://127.0.0.1:15702";
const DEFAULT_PORT: u16 = 15702;

pub struct Editor {
    pub endpoint: Endpoint,
    next_id: AtomicU64,
}

#[derive(Debug)]
pub enum CallError {
    /// The editor is not running / not listening.
    Unreachable(String),
    /// The editor answered with a JSON-RPC error.
    Rpc { code: i64, message: String, data: Option<Value> },
    /// Anything else (bad response, I/O, timeout).
    Other(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Unreachable(e) => write!(
                f,
                "The Bevy editor is not reachable ({e}). It is probably not running: call the editor_launch tool \
                 (CLI: bevy-editor-mcp launch) to start it, then retry."
            ),
            CallError::Rpc { code, message, data } => {
                write!(f, "editor error {code}: {message}")?;
                if let Some(d) = data.as_ref().filter(|d| !d.is_null()) {
                    write!(f, " ({d})")?;
                }
                Ok(())
            }
            CallError::Other(e) => f.write_str(e),
        }
    }
}

/// What `editor.recompile` came to, from `editor.info`'s `game_code` once
/// the build is over and `editor.code_errors` (see [`Editor::recompile_and_wait`]).
pub fn recompile_report(code: &Value, errors: Option<&Value>) -> Value {
    let rust_errors: Vec<Value> = errors
        .and_then(|e| e["errors"].as_array())
        .map(|list| list.iter().filter(|e| e["kind"] == "rust").cloned().collect())
        .unwrap_or_default();
    let (result, note) = if code["needs_restart"] == true {
        ("needs_restart", "The engine's own crates were rebuilt while the editor ran: close the editor and start it again.")
    } else if !code["last_error"].is_null() {
        ("failed", "Nothing was loaded: the code that was loaded before keeps running. Fix the errors and recompile.")
    } else if code["pending"] == true {
        ("pending", "Compiled. It loads as soon as the editor can swap it in: when Play stops (editor_stop), or a mouse drag ends.")
    } else {
        ("loaded", "The editor runs this code now.")
    };
    json!({
        "result": result,
        "note": note,
        "generation": code["generation"],
        "last_error": code["last_error"],
        "errors": rust_errors,
        "last_reload": code["last_reload"],
    })
}

impl Editor {
    pub fn new(url: &str) -> Result<Self, String> {
        Ok(Self { endpoint: Endpoint::parse(url)?, next_id: AtomicU64::new(1) })
    }

    /// `editor.recompile`, then wait until the build is over and its library
    /// is loaded (the editor builds in the background and answers the call
    /// at once). The answer says how it went ([`recompile_report`]). An
    /// editor that links the game in (no hot reload) restarts instead: its
    /// own answer is returned as it is.
    pub fn recompile_and_wait(&self, params: Option<Value>, timeout: Duration) -> Result<Value, CallError> {
        let started = self.call("editor.recompile", params)?;
        if started["game_code"]["mode"] != "hot_reload" {
            return Ok(started);
        }
        let deadline = Instant::now() + timeout;
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let info = self.call("editor.info", None)?;
            if info["game_code"]["compiling"] == true {
                if Instant::now() < deadline {
                    continue;
                }
                return Ok(json!({
                    "result": "compiling",
                    "note": format!("Still compiling after {:.0} s: read game_code in editor_info until compiling is false.", timeout.as_secs_f32()),
                    "generation": info["game_code"]["generation"],
                }));
            }
            // The library is swapped in on the frame after it arrives.
            std::thread::sleep(Duration::from_millis(150));
            let info = self.call("editor.info", None)?;
            let code = &info["game_code"];
            let errors = if code["last_error"].is_null() { None } else { self.call("editor.code_errors", None).ok() };
            return Ok(recompile_report(code, errors.as_ref()));
        }
    }

    /// Call any BRP method. `params: None` omits the field.
    pub fn call(&self, method: &str, params: Option<Value>) -> Result<Value, CallError> {
        // The editor builds its UI tree (editor.ui_find, ui_click target) only
        // while the API is in use; the first call after a pause asks to retry.
        for _ in 0..10 {
            match self.call_timeout(method, params.clone(), Duration::from_secs(120)) {
                Err(CallError::Rpc { message, .. }) if message.contains("UI tree is being captured") => {
                    std::thread::sleep(Duration::from_millis(150));
                }
                other => return other,
            }
        }
        self.call_timeout(method, params, Duration::from_secs(120))
    }

    pub fn call_timeout(&self, method: &str, params: Option<Value>, timeout: Duration) -> Result<Value, CallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut req = json!({ "jsonrpc": "2.0", "id": id, "method": method });
        if let Some(p) = params {
            req["params"] = p;
        }
        let body = serde_json::to_vec(&req).expect("serializable");
        let (status, resp) = post_json(&self.endpoint, &body, timeout).map_err(|e| match e {
            HttpError::Connect(m) => CallError::Unreachable(m),
            HttpError::Io(m) => CallError::Other(m),
        })?;
        let v: Value = serde_json::from_slice(&resp).map_err(|e| {
            let text = String::from_utf8_lossy(&resp);
            CallError::Other(format!("editor returned HTTP {status} with a non-JSON body ({e}): {}", truncate(&text, 500)))
        })?;
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            return Err(CallError::Rpc {
                code: err.get("code").and_then(Value::as_i64).unwrap_or(0),
                message: err.get("message").and_then(Value::as_str).unwrap_or("unknown error").to_string(),
                data: err.get("data").cloned(),
            });
        }
        match v.get("result") {
            Some(r) => Ok(r.clone()),
            None => Err(CallError::Other(format!("editor returned HTTP {status} without result or error: {}", truncate(&v.to_string(), 500)))),
        }
    }

    /// `editor.screenshot`, then wait for the PNG to be written. Returns (result, absolute path, bytes).
    pub fn screenshot(&self, params: Option<Value>) -> Result<(Value, PathBuf, Vec<u8>), CallError> {
        let started = SystemTime::now();
        let result = self.call("editor.screenshot", params)?;
        let path_str = result
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| CallError::Other(format!("editor.screenshot returned no 'path': {result}")))?;
        let mut path = PathBuf::from(path_str);
        if path.is_relative() {
            // Relative paths are relative to the project dir.
            if let Ok(info) = self.call("editor.info", None)
                && let Some(dir) = info.get("project_dir").and_then(Value::as_str)
            {
                path = Path::new(dir).join(path);
            }
        }
        let bytes = wait_for_file(&path, started, Duration::from_secs(10)).map_err(CallError::Other)?;
        Ok((result, path, bytes))
    }

    /// Start the editor if it isn't answering, then wait for it. Returns a JSON report.
    pub fn launch(&self, project: Option<&str>, wait: Duration) -> Result<Value, String> {
        match self.call_timeout("editor.info", None, Duration::from_secs(5)) {
            Ok(info) => return Ok(json!({ "already_running": true, "url": self.endpoint.url, "info": info })),
            Err(CallError::Unreachable(_)) => {}
            Err(e) => return Err(format!("something answers at {} but editor.info failed: {e}", self.endpoint.url)),
        }
        let exe = editor_exe();
        let log_path = std::env::temp_dir().join("bevy-editor-mcp-launch.log");
        let log = std::fs::File::create(&log_path).map_err(|e| format!("cannot create {}: {e}", log_path.display()))?;
        let log_err = log.try_clone().map_err(|e| e.to_string())?;

        let mut cmd = Command::new(&exe);
        if let Some(p) = project.filter(|p| !p.trim().is_empty()) {
            let dir = PathBuf::from(p);
            let dir = if dir.is_relative() { std::env::current_dir().map(|c| c.join(&dir)).unwrap_or(dir) } else { dir };
            cmd.arg("--project").arg(dir);
        } else {
            // Without a project the editor would show its Project Hub, which
            // has no API: open the bundled sample project, as before the hub.
            cmd.arg("--no-hub");
        }
        if self.endpoint.port != DEFAULT_PORT {
            cmd.arg("--port").arg(self.endpoint.port.to_string());
        }
        add_library_dirs(&mut cmd);
        // Never inherit our stdout: it carries the MCP protocol.
        cmd.stdin(Stdio::null()).stdout(Stdio::from(log)).stderr(Stdio::from(log_err));
        detach(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "could not start the editor ({}): {e}. Build it with `cargo build --workspace` (it must sit next to \
                 bevy-editor-mcp or be on PATH).",
                exe.display()
            )
        })?;
        let pid = child.id();
        let deadline = Instant::now() + wait;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!(
                    "the editor exited during startup ({status}). Last log lines from {}:\n{}",
                    log_path.display(),
                    log_tail(&log_path, 30)
                ));
            }
            match self.call_timeout("editor.info", None, Duration::from_secs(5)) {
                Ok(info) => {
                    return Ok(json!({
                        "launched": true,
                        "pid": pid,
                        "exe": exe.display().to_string(),
                        "url": self.endpoint.url,
                        "log": log_path.display().to_string(),
                        "info": info,
                    }));
                }
                Err(CallError::Unreachable(_)) | Err(CallError::Other(_)) if Instant::now() < deadline => {}
                Err(e) => {
                    return Err(format!(
                        "the editor (pid {pid}) started but did not answer within {} s: {e}. It may still be loading; \
                         call editor_info again shortly. Log: {}",
                        wait.as_secs(),
                        log_path.display()
                    ));
                }
            }
        }
    }
}

/// `bevy-editor` next to this executable, else rely on PATH.
fn editor_exe() -> PathBuf {
    let name = if cfg!(windows) { "bevy-editor.exe" } else { "bevy-editor" };
    if let Ok(me) = std::env::current_exe()
        && let Some(dir) = me.parent()
    {
        let p = dir.join(name);
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("bevy-editor")
}

/// An editor built for game-code reload links Bevy and the Rust standard
/// library as shared libraries: put this build's folders for them (recorded by
/// build.rs) on the library path, as `cargo run` does.
fn add_library_dirs(cmd: &mut Command) {
    let var = if cfg!(windows) {
        "PATH"
    } else if cfg!(target_os = "macos") {
        "DYLD_FALLBACK_LIBRARY_PATH"
    } else {
        "LD_LIBRARY_PATH"
    };
    let mut dirs: Vec<PathBuf> = std::env::split_paths(env!("BEVY_EDITOR_LIBRARY_DIRS")).filter(|d| d.is_dir()).collect();
    if dirs.is_empty() {
        return;
    }
    if let Some(current) = std::env::var_os(var) {
        dirs.extend(std::env::split_paths(&current));
    }
    if let Ok(joined) = std::env::join_paths(dirs) {
        cmd.env(var, joined);
    }
}

#[cfg(windows)]
fn detach(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(unix)]
fn detach(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    cmd.process_group(0);
}

#[cfg(not(any(windows, unix)))]
fn detach(_cmd: &mut Command) {}

fn log_tail(path: &Path, lines: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

const PNG_END: &[u8] = &[0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82]; // "IEND" + CRC

/// Wait until `path` exists, was written after `since`, and is complete (PNG IEND chunk present, or the size
/// stopped changing for non-PNG files).
fn wait_for_file(path: &Path, since: SystemTime, timeout: Duration) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + timeout;
    let since = since.checked_sub(Duration::from_millis(500)).unwrap_or(since);
    let mut last_len = None;
    loop {
        if let Ok(meta) = std::fs::metadata(path) {
            let fresh = meta.modified().map(|m| m >= since).unwrap_or(true);
            let len = meta.len();
            if fresh && len > 0 {
                if let Ok(bytes) = std::fs::read(path)
                    && (bytes.ends_with(PNG_END) || (last_len == Some(len) && !bytes.starts_with(b"\x89PNG")))
                {
                    return Ok(bytes);
                }
                last_len = Some(len);
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "the screenshot was requested but {} was not written within {} s (is the editor window minimized?)",
                path.display(),
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Standard base64 (RFC 4648) with padding.
pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_vectors() {
        for (i, o) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(i.as_bytes()), o);
        }
        assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
    }
}
