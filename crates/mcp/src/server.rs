//! MCP server over stdio: newline-delimited JSON-RPC 2.0.
//! stdout carries protocol messages only; diagnostics go to stderr.

use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::{Value, json};

use crate::editor::Editor;
use crate::tools;

/// Protocol versions we can speak (the feature set we use is the same in all of them).
const SUPPORTED_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const PREFERRED_VERSION: &str = "2025-06-18";

const INSTRUCTIONS: &str = "Controls a running Bevy game editor (a Unity-like editor for Bevy 0.19). \
Start with editor_info; if the editor is not reachable, call editor_launch. \
Explore with editor_scene_tree / editor_find / editor_entity, build with editor_spawn, editor_set_transform, \
editor_set_material and editor_set_component, check your work with editor_screenshot (returns the image), and \
persist it with editor_save_scene. Entities are referenced by numeric id, name ('Cube') or path ('Parent/Child'). \
Vectors are [x,y,z]; rotations are Euler degrees [pitch,yaw,roll]; colors are '#rrggbb', CSS names or [r,g,b(,a)] 0..1. \
Component values use Bevy reflect JSON (Vec3 [x,y,z], Quat [x,y,z,w], Color {\"Srgba\":{\"red\":..}}). \
Use editor_batch for many edits at once (one undo step). editor_undo reverts mistakes. \
bevy_rpc reaches raw Bevy Remote Protocol methods (world.query, registry.schema, ...).";

type Out = Arc<Mutex<std::io::Stdout>>;

fn send(out: &Out, msg: &Value) {
    let line = serde_json::to_string(msg).expect("serializable");
    let mut o = out.lock().unwrap_or_else(|p| p.into_inner());
    // A broken pipe means the client is gone; nothing useful to do.
    let _ = writeln!(o, "{line}");
    let _ = o.flush();
}

fn error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn serve(editor: Editor) {
    let editor = Arc::new(editor);
    let out: Out = Arc::new(Mutex::new(std::io::stdout()));
    eprintln!("bevy-editor-mcp {} serving MCP on stdio; editor at {}", env!("CARGO_PKG_VERSION"), editor.endpoint.url);

    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                eprintln!("bevy-editor-mcp: stdin error: {e}");
                break;
            }
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                send(&out, &error(Value::Null, -32700, format!("parse error: {e}")));
                continue;
            }
        };
        workers.retain(|w| !w.is_finished());
        if let Value::Array(batch) = msg {
            // JSON-RPC batch (older protocol versions): handle in order, answer with one array.
            let replies: Vec<Value> = batch.into_iter().filter_map(|m| handle(&editor, m)).collect();
            if !replies.is_empty() {
                send(&out, &Value::Array(replies));
            }
            continue;
        }
        let is_tool_call = msg.get("method").and_then(Value::as_str) == Some("tools/call") && msg.get("id").is_some();
        if is_tool_call {
            // Tool calls can take a while (launch, screenshots): don't block pings and other requests.
            let (editor, out) = (editor.clone(), out.clone());
            workers.push(std::thread::spawn(move || {
                if let Some(reply) = handle(&editor, msg) {
                    send(&out, &reply);
                }
            }));
        } else if let Some(reply) = handle(&editor, msg) {
            send(&out, &reply);
        }
    }
    for w in workers {
        let _ = w.join();
    }
    eprintln!("bevy-editor-mcp: stdin closed, exiting");
}

/// Handle one message; `None` for notifications and responses.
fn handle(editor: &Editor, msg: Value) -> Option<Value> {
    let Some(obj) = msg.as_object() else {
        return Some(error(Value::Null, -32600, "invalid request: expected a JSON object"));
    };
    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // A response to something we never send, or garbage.
        return id.map(|id| error(id, -32600, "invalid request: missing method"));
    };
    let Some(id) = id else {
        // Notification (notifications/initialized, notifications/cancelled, ...): nothing to answer.
        return None;
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PREFERRED_VERSION);
            let version = if SUPPORTED_VERSIONS.contains(&requested) { requested } else { PREFERRED_VERSION };
            let client = params.pointer("/clientInfo/name").and_then(Value::as_str).unwrap_or("?");
            eprintln!("bevy-editor-mcp: initialize from {client} (requested {requested}, using {version})");
            ok(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "bevy-editor-mcp", "title": "Bevy Editor", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "ping" => ok(id, json!({})),
        "tools/list" => ok(id, json!({ "tools": tools::tool_list() })),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(id, -32602, "tools/call needs params.name"));
            };
            if !tools::is_known_tool(name) {
                return Some(error(id, -32602, format!("unknown tool '{name}'")));
            }
            let args = match params.get("arguments") {
                None | Some(Value::Null) => None,
                Some(Value::Object(m)) => Some(m.clone()),
                Some(_) => return Some(error(id, -32602, "tools/call arguments must be an object")),
            };
            ok(id, tools::call_tool(editor, name, args))
        }
        // Empty lists for capabilities we don't offer, in case a client asks anyway.
        "resources/list" => ok(id, json!({ "resources": [] })),
        "resources/templates/list" => ok(id, json!({ "resourceTemplates": [] })),
        "prompts/list" => ok(id, json!({ "prompts": [] })),
        _ => error(id, -32601, format!("method not found: {method}")),
    })
}
