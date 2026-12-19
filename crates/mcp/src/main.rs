//! `bevy-editor-mcp`: lets an LLM drive the Bevy editor.
//!
//! - No subcommand: MCP server over stdio (register it in `.mcp.json`).
//! - `call <method> [params]`: call one method and print the result JSON (for shells).
//! - `tools`: print the MCP tool list. `docs`: print the Markdown method table.
//! - `launch [--project <dir>]`: start the editor if it isn't running.
//!
//! The editor URL comes from `--url <url>`, else `BEVY_EDITOR_URL`, else `http://127.0.0.1:15702`.
//! See `docs/LLM_CONTROL.md`.

mod editor;
mod http;
mod server;
mod tools;

use std::io::Read;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::Value;

use crate::editor::{DEFAULT_URL, Editor};

const USAGE: &str = "\
bevy-editor-mcp: drive the Bevy editor from an LLM.

USAGE:
  bevy-editor-mcp [--url <url>]                          MCP server on stdio (what .mcp.json runs)
  bevy-editor-mcp [--url <url>] call <method> [params]   call a method, print the result JSON
  bevy-editor-mcp [--url <url>] launch [--project <dir>] start the editor if it isn't running
  bevy-editor-mcp tools                                  print the MCP tool list (JSON)
  bevy-editor-mcp docs                                   print the method table (Markdown)

  <method>  editor.spawn, spawn, editor_spawn, or any BRP method (world.query, rpc.discover, ...)
  [params]  JSON text, @file.json, or - to read JSON from stdin. Default: no params.
  --url     editor remote URL (default: $BEVY_EDITOR_URL or http://127.0.0.1:15702)

EXAMPLES:
  bevy-editor-mcp call info
  bevy-editor-mcp call spawn '{\"kind\":\"cube\",\"name\":\"Box\",\"position\":[0,1,0],\"color\":\"red\"}'
  echo '{\"entity\":\"Box\",\"position\":[2,1,0]}' | bevy-editor-mcp call set_transform -
";

/// A result on stdout. A reader that stopped reading (`| head`) is not an
/// error worth a panic message.
fn print_out(text: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stdout().lock(), "{text}");
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut url = std::env::var("BEVY_EDITOR_URL").ok().filter(|u| !u.trim().is_empty());
    if let Some(i) = args.iter().position(|a| a == "--url") {
        if i + 1 >= args.len() {
            eprintln!("--url needs a value\n\n{USAGE}");
            return ExitCode::from(2);
        }
        url = Some(args.remove(i + 1));
        args.remove(i);
    } else if let Some(i) = args.iter().position(|a| a.starts_with("--url=")) {
        url = Some(args.remove(i)["--url=".len()..].to_string());
    }
    let url = url.unwrap_or_else(|| DEFAULT_URL.to_string());
    let editor = match Editor::new(&url) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("bevy-editor-mcp: {e}");
            return ExitCode::from(2);
        }
    };

    match args.first().map(String::as_str) {
        None | Some("serve") => {
            server::serve(editor);
            ExitCode::SUCCESS
        }
        Some("-h" | "--help" | "help") => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some("-V" | "--version") => {
            println!("bevy-editor-mcp {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("tools") => {
            print_out(&tools::pretty(&Value::Array(tools::tool_list())));
            ExitCode::SUCCESS
        }
        Some("docs") => {
            print!("{}", editor_api_spec::methods_markdown());
            ExitCode::SUCCESS
        }
        Some("launch") => {
            let project = args.iter().position(|a| a == "--project").and_then(|i| args.get(i + 1)).cloned();
            report(editor.launch(project.as_deref(), Duration::from_secs(60)))
        }
        Some("call") => {
            let Some(method) = args.get(1) else {
                eprintln!("call needs a method name\n\n{USAGE}");
                return ExitCode::from(2);
            };
            let params = match args.get(2).map(|s| read_params(s)).transpose() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("bevy-editor-mcp: {e}");
                    return ExitCode::from(2);
                }
            };
            let method = resolve_method(method);
            if method == "editor.screenshot" {
                return report(
                    editor
                        .screenshot(params)
                        .map(|(mut result, path, bytes)| {
                            result["path"] = Value::String(path.display().to_string());
                            result["pending"] = Value::Bool(false);
                            result["bytes"] = bytes.len().into();
                            result
                        })
                        .map_err(|e| e.to_string()),
                );
            }
            // `"wait": true` (the MCP tool's default): until the build is over.
            if method == "editor.recompile" && params.as_ref().is_some_and(|p| p["wait"] == true) {
                let mut params = params.unwrap_or_default();
                let timeout = params["timeout"].as_f64().unwrap_or(600.0).clamp(1.0, 3600.0);
                if let Some(map) = params.as_object_mut() {
                    map.remove("wait");
                    map.remove("timeout");
                }
                return report(editor.recompile_and_wait(Some(params), Duration::from_secs_f64(timeout)).map_err(|e| e.to_string()));
            }
            report(editor.call(&method, params).map_err(|e| e.to_string()))
        }
        Some(other) => {
            eprintln!("unknown command '{other}'\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn report(r: Result<Value, String>) -> ExitCode {
    match r {
        Ok(v) => {
            print_out(&tools::pretty(&v));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `spawn` / `editor_spawn` / `editor.spawn` -> `editor.spawn`; other names pass through.
fn resolve_method(m: &str) -> String {
    if m.contains('.') {
        return m.to_string();
    }
    if let Some(spec) = editor_api_spec::find_by_tool_name(m) {
        return spec.name.to_string();
    }
    if let Some(spec) = editor_api_spec::find(&format!("editor.{m}")) {
        return spec.name.to_string();
    }
    m.to_string()
}

fn read_params(arg: &str) -> Result<Value, String> {
    let text = if arg == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| format!("reading stdin: {e}"))?;
        s
    } else if let Some(path) = arg.strip_prefix('@') {
        std::fs::read_to_string(path).map_err(|e| format!("reading {path}: {e}"))?
    } else {
        arg.to_string()
    };
    serde_json::from_str(text.trim()).map_err(|e| format!("params are not valid JSON ({e}): {text}"))
}
