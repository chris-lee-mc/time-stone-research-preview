//! Hermes' JSON-RPC stdio bridge. Authority and receiver are fixed by the host.

use crate::ascii_json;
use crate::authority::{Inspection, Operation, keys};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

const MAX_LINE: usize = 64 * 1024;
const PROTOCOL: &str = "2025-06-18";

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn tools() -> Value {
    let tools = [
        (
            "verify",
            "Verify an inspection grant for the Hermes receiver.",
        ),
        (
            "plan_resume",
            "Plan a dry-run inspection for the Hermes receiver; never execute it.",
        ),
    ]
    .map(|(name, description)| {
        json!({
            "name": name, "description": description,
            "inputSchema": {
                "type": "object", "properties": {"grant_id": {"type": "string", "minLength": 1}},
                "required": ["grant_id"], "additionalProperties": false
            },
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false}
        })
    });
    json!({"tools": tools})
}

pub fn handle(message: Value, authority: &dyn Inspection) -> Option<Value> {
    let id = &message["id"];
    let method = match message["method"].as_str() {
        Some(method)
            if message["jsonrpc"] == "2.0"
                && (id.is_null() || id.is_string() || id.is_i64() || id.is_u64()) =>
        {
            method
        }
        _ => return Some(error(&Value::Null, -32600, "Invalid Request")),
    };
    let object = message.as_object()?;
    if !object.contains_key("id") {
        return None;
    }
    let empty = json!({});
    let params = object.get("params").unwrap_or(&empty);
    if !params.is_object() {
        return Some(error(id, -32602, "Invalid params"));
    }
    let result = match method {
        "initialize" if params["protocolVersion"].is_string() => json!({
            "protocolVersion": PROTOCOL, "capabilities": {"tools": {}},
            "serverInfo": {"name": "time-stone-inspection", "version": "1.0.0"}
        }),
        "initialize" => return Some(error(id, -32602, "Invalid params")),
        "ping" => empty,
        "tools/list" => tools(),
        "tools/call" => {
            let outcome = params["name"].as_str().and_then(Operation::parse).zip(
                params
                    .get("arguments")
                    .filter(|args| keys(args, &["grant_id"]))
                    .and_then(|args| args["grant_id"].as_str())
                    .filter(|id| !id.is_empty()),
            );
            let Some((operation, grant_id)) = outcome else {
                return Some(error(id, -32602, "Invalid tool or arguments"));
            };
            let outcome = authority.inspect(operation, grant_id);
            if outcome.is_object() {
                json!({"content": [{"type": "text", "text": ascii_json(&outcome)}], "isError": false})
            } else {
                json!({"content": [{"type": "text", "text": "{\"status\":\"refused\"}"}], "isError": true})
            }
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

pub fn serve(authority: &dyn Inspection) -> crate::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        let mut exceeded = false;
        let mut seen_bytes = false;
        loop {
            let available = input.fill_buf()?;
            if available.is_empty() {
                break;
            }
            seen_bytes = true;
            let newline = available.iter().position(|&byte| byte == b'\n');
            let count = newline.map_or(available.len(), |position| position + 1);
            if line.len() + count > MAX_LINE {
                exceeded = true;
            }
            if !exceeded {
                line.extend_from_slice(&available[..count]);
            }
            input.consume(count);
            if newline.is_some() {
                break;
            }
        }
        if !seen_bytes {
            return Ok(());
        }
        let response = if exceeded {
            Some(error(&Value::Null, -32700, "Parse error"))
        } else {
            match serde_json::from_slice(&line) {
                Ok(message) => handle(message, authority),
                Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
            }
        };
        if let Some(response) = response {
            writeln!(output, "{}", ascii_json(&response))?;
            output.flush()?;
        }
    }
}
