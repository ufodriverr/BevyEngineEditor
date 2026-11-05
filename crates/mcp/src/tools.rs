//! MCP tool definitions (generated from `editor_api_spec`) and tool calls.

use std::time::Duration;

use editor_api_spec::{METHODS, find_by_tool_name, tool_name};
use serde_json::{Map, Value, json};

use crate::editor::{Editor, base64};

const BEVY_RPC_HELP: &str = "Call any Bevy Remote Protocol method directly and return its raw result. Built-ins: \
world.query, world.get_components, world.insert_components, world.mutate_components, world.remove_components, \
world.spawn_entity, world.despawn_entity, world.reparent_entities, world.list_components, world.get_resources, \
world.mutate_resources, world.list_resources, registry.schema, schedule.list, schedule.graph, rpc.discover; \
editor.* methods work too. Changes made with world.* are NOT recorded for editor undo; prefer the editor_* tools.";

const BEVY_RPC_SCHEMA: &str = r#"{"type":"object","properties":{
"method":{"type":"string","description":"BRP method name, e.g. 'world.query' or 'registry.schema'."},
"params":{"description":"The method's params (any JSON, usually an object). Omit for methods without params."}
},"required":["method"]}"#;

const LAUNCH_HELP: &str = "Start the Bevy editor if it is not running, wait until its remote API answers (up to \
60 s) and return editor.info. If it is already running this just returns editor.info. Call this when other tools \
report that the editor is not reachable.";

const LAUNCH_SCHEMA: &str = r#"{"type":"object","properties":{
"project":{"type":"string","description":"Project directory to open (created if missing). Default: the editor's bundled sample project."}
}}"#;

/// The `tools/list` result entries.
pub fn tool_list() -> Vec<Value> {
    let mut tools: Vec<Value> = METHODS
        .iter()
        .map(|m| {
            let mut schema: Value = serde_json::from_str(m.params_schema).expect("api_spec schemas are valid JSON");
            let mut description = m.help.to_string();
            if m.name == "editor.screenshot" {
                schema["properties"]["inline"] = json!({
                    "type": "boolean",
                    "description": "Return the PNG inline as an image (default true). false = only the file path."
                });
                description.push_str(" The image is returned inline unless inline=false.");
            }
            json!({ "name": tool_name(m.name), "description": description, "inputSchema": schema })
        })
        .collect();
    tools.push(json!({
        "name": "bevy_rpc",
        "description": BEVY_RPC_HELP,
        "inputSchema": serde_json::from_str::<Value>(BEVY_RPC_SCHEMA).expect("valid"),
    }));
    tools.push(json!({
        "name": "editor_launch",
        "description": LAUNCH_HELP,
        "inputSchema": serde_json::from_str::<Value>(LAUNCH_SCHEMA).expect("valid"),
    }));
    tools
}

pub fn is_known_tool(name: &str) -> bool {
    name == "bevy_rpc" || name == "editor_launch" || find_by_tool_name(name).is_some()
}

/// Run a tool; returns the MCP `CallToolResult`.
pub fn call_tool(editor: &Editor, name: &str, args: Option<Map<String, Value>>) -> Value {
    match run(editor, name, args) {
        Ok(content) => json!({ "content": content }),
        Err(message) => json!({ "content": [text(message)], "isError": true }),
    }
}

fn run(editor: &Editor, name: &str, args: Option<Map<String, Value>>) -> Result<Vec<Value>, String> {
    let mut args = args.unwrap_or_default();
    match name {
        "bevy_rpc" => {
            let method = args
                .get("method")
                .and_then(Value::as_str)
                .ok_or("bevy_rpc needs 'method' (e.g. 'world.query')")?
                .to_string();
            let params = args.remove("params").filter(|p| !p.is_null());
            let result = editor.call(&method, params).map_err(|e| e.to_string())?;
            Ok(vec![text(pretty(&result))])
        }
        "editor_launch" => {
            let project = args.get("project").and_then(Value::as_str);
            let report = editor.launch(project, Duration::from_secs(60))?;
            Ok(vec![text(pretty(&report))])
        }
        "editor_screenshot" => {
            let inline = args.remove("inline").and_then(|v| v.as_bool()).unwrap_or(true);
            let (result, path, bytes) = editor.screenshot(Some(Value::Object(args))).map_err(|e| e.to_string())?;
            let mut out = result.clone();
            out["path"] = json!(path.display().to_string());
            out["pending"] = json!(false);
            out["bytes"] = json!(bytes.len());
            let mut content = vec![text(pretty(&out))];
            if inline {
                content.push(json!({ "type": "image", "data": base64(&bytes), "mimeType": "image/png" }));
            }
            Ok(content)
        }
        _ => {
            let spec = find_by_tool_name(name).ok_or_else(|| format!("unknown tool '{name}'"))?;
            let result = editor.call(spec.name, Some(Value::Object(args))).map_err(|e| e.to_string())?;
            Ok(vec![text(pretty(&result))])
        }
    }
}

fn text(s: String) -> Value {
    json!({ "type": "text", "text": s })
}

pub fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_well_formed() {
        let tools = tool_list();
        assert_eq!(tools.len(), METHODS.len() + 2);
        let mut names = std::collections::HashSet::new();
        for t in &tools {
            let name = t["name"].as_str().unwrap();
            assert!(names.insert(name.to_string()), "duplicate tool {name}");
            assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'), "bad tool name {name}");
            assert!(is_known_tool(name));
            assert_eq!(t["inputSchema"]["type"], "object");
            assert!(!t["description"].as_str().unwrap().is_empty());
        }
    }
}
