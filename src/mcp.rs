use std::io::{self, BufRead, Write};
use std::path::Path;

use anyhow::Result;
use serde_json::{Value, json};

use crate::config::JujilinConfig;
use crate::db::{self, DbOperation};
use crate::memory;
use crate::scanner;
use crate::state::{self, Dossier, EdgeCase, Scope, compute_run_hash};

/// Run a newline-delimited JSON-RPC 2.0 MCP server over stdio.
pub fn run_stdio_server(root: &Path) -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_message(root, &line) {
            serde_json::to_writer(&mut out, &resp)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

fn tool_ok(val: Value) -> Value {
    json!({
        "content": [{
            "type": "text",
            "text": serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string())
        }],
        "isError": false
    })
}

fn tool_err(msg: &str) -> Value {
    json!({
        "content": [{
            "type": "text",
            "text": msg
        }],
        "isError": true
    })
}

fn tools_manifest() -> Value {
    json!([
        {
            "name": "jujilin_status",
            "description": "Get active (or specified) verification run status, dossier hash, and approval state.",
            "inputSchema": {
                "type": "object",
                "properties": { "run": { "type": "string" } }
            }
        },
        {
            "name": "jujilin_get_guidelines",
            "description": "Return resolved project, module, and external-project verification guidelines.",
            "inputSchema": {
                "type": "object",
                "properties": { "run": { "type": "string" } }
            }
        },
        {
            "name": "jujilin_scan_blast_radius",
            "description": "Scan primary and registered external repositories for symbols, SQL triggers/procs, and call graph edges.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "run": { "type": "string" },
                    "symbols": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["symbols"]
            }
        },
        {
            "name": "jujilin_get_db_permissions",
            "description": "Inspect configured database access permissions (access_mode, DML/DDL flags, allowed/denied tables, row limits).",
            "inputSchema": {
                "type": "object",
                "properties": { "db": { "type": "string" } }
            }
        },
        {
            "name": "jujilin_db_query",
            "description": "Execute a permission-checked read-only SQL query against a configured database.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "db": { "type": "string" },
                    "sql": { "type": "string" }
                },
                "required": ["db", "sql"]
            }
        },
        {
            "name": "jujilin_db_dry_run",
            "description": "Execute a candidate SQL statement inside an explicit BEGIN...ROLLBACK shadow transaction and return before/after row diffs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "db": { "type": "string" },
                    "sql": { "type": "string" },
                    "watch_tables": { "type": "array", "items": { "type": "string" } },
                    "run": { "type": "string" }
                },
                "required": ["db", "sql"]
            }
        },
        {
            "name": "jujilin_search_memory",
            "description": "Search institutional tribal-knowledge memory from previously approved runs matching symbols, files, or modules.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbols": { "type": "array", "items": { "type": "string" } },
                    "files": { "type": "array", "items": { "type": "string" } },
                    "modules": { "type": "array", "items": { "type": "string" } },
                    "limit": { "type": "integer" }
                }
            }
        },
        {
            "name": "jujilin_record_edge_case",
            "description": "Record or update an edge case inside dossier.json for the active (or specified) verification run.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "run": { "type": "string" },
                    "id": { "type": "string" },
                    "title": { "type": "string" },
                    "scenario": { "type": "string" },
                    "mitigation": { "type": "string" },
                    "context": { "type": "string" },
                    "example": { "type": "string" },
                    "expected_behavior": { "type": "string" },
                    "status": { "type": "string" }
                },
                "required": ["id", "title", "scenario", "mitigation"]
            }
        }
    ])
}

fn str_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn str_vec_arg(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn call_tool(root: &Path, name: &str, args: &Value) -> Value {
    let run_id_opt = str_arg(args, "run").or_else(|| state::read_active_run(root).ok().flatten());
    match name {
        "jujilin_status" => {
            let Some(run_id) = run_id_opt else {
                return tool_err("No active run found.");
            };
            let rdir = state::run_dir(root, &run_id);
            let Ok(scope) = state::read_json::<Scope>(&rdir.join("scope.json")) else {
                return tool_err(&format!("Run '{run_id}' not found."));
            };
            let Ok(dossier) = state::read_json::<Dossier>(&rdir.join("dossier.json")) else {
                return tool_err(&format!("dossier.json missing for run '{run_id}'."));
            };
            let hash = compute_run_hash(&scope, &dossier).unwrap_or_default();
            let approval: Option<state::Approval> =
                state::read_optional_json(&rdir.join("approval.json")).ok().flatten();
            tool_ok(json!({
                "run_id": run_id,
                "title": scope.title,
                "hash": hash,
                "risk_level": dossier.risk_level,
                "approved": approval.as_ref().is_some_and(|a| a.dossier_sha256 == hash),
                "symbols": scope.symbols,
                "modules": scope.modules
            }))
        }
        "jujilin_get_guidelines" => {
            let cfg = match JujilinConfig::load_optional(root) {
                Ok(c) => c,
                Err(e) => return tool_err(&format!("{e:#}")),
            };
            let scope = run_id_opt
                .and_then(|id| state::read_json::<Scope>(&state::run_dir(root, &id).join("scope.json")).ok())
                .unwrap_or_else(|| Scope {
                    task_id: String::new(),
                    title: String::new(),
                    project_name: cfg.display_project_name(root),
                    primary_repo: root.to_string_lossy().to_string(),
                    modules: Vec::new(),
                    symbols: Vec::new(),
                    external_projects: Vec::new(),
                    created_at: String::new(),
                });
            let list: Vec<Value> = cfg
                .resolve_guidelines(&scope)
                .into_iter()
                .map(|g| {
                    json!({
                        "scope": g.scope_label,
                        "title": g.title,
                        "category": g.category,
                        "severity": g.severity,
                        "description": g.description
                    })
                })
                .collect();
            tool_ok(json!({ "guidelines": list }))
        }
        "jujilin_scan_blast_radius" => {
            let Some(run_id) = run_id_opt else {
                return tool_err("No active run found.");
            };
            let rdir = state::run_dir(root, &run_id);
            let Ok(scope) = state::read_json::<Scope>(&rdir.join("scope.json")) else {
                return tool_err(&format!("Run '{run_id}' not found."));
            };
            let symbols = str_vec_arg(args, "symbols");
            match scanner::scan_scope(&scope, &symbols, 15, 200, false) {
                Ok(report) => tool_ok(serde_json::to_value(report).unwrap_or(json!({}))),
                Err(e) => tool_err(&format!("{e:#}")),
            }
        }
        "jujilin_get_db_permissions" => {
            let cfg = match JujilinConfig::load_optional(root) {
                Ok(c) => c,
                Err(e) => return tool_err(&format!("{e:#}")),
            };
            let filter = str_arg(args, "db");
            let dbs: Vec<Value> = cfg
                .databases
                .iter()
                .filter(|d| filter.as_deref().is_none_or(|f| f == d.name))
                .map(|d| {
                    let inspect = db::evaluate_db_permission(d, DbOperation::Inspect, None, &[]);
                    json!({
                        "name": d.name,
                        "engine": d.engine,
                        "permissions": d.permissions,
                        "inspect_allowed": inspect.allowed
                    })
                })
                .collect();
            tool_ok(json!({ "databases": dbs }))
        }
        "jujilin_db_query" => {
            let cfg = match JujilinConfig::load_optional(root) {
                Ok(c) => c,
                Err(e) => return tool_err(&format!("{e:#}")),
            };
            let (Some(db_name), Some(sql)) = (str_arg(args, "db"), str_arg(args, "sql")) else {
                return tool_err("Missing required arguments 'db' and 'sql'.");
            };
            let Some(db_cfg) = cfg.databases.iter().find(|d| d.name == db_name) else {
                return tool_err(&format!("Database '{db_name}' is not configured in jujilin.yaml."));
            };
            match db::run_db_query(root, db_cfg, &sql) {
                Ok(res) => tool_ok(serde_json::to_value(res).unwrap_or(json!({}))),
                Err(e) => tool_err(&format!("{e:#}")),
            }
        }
        "jujilin_db_dry_run" => {
            let cfg = match JujilinConfig::load_optional(root) {
                Ok(c) => c,
                Err(e) => return tool_err(&format!("{e:#}")),
            };
            let (Some(db_name), Some(sql)) = (str_arg(args, "db"), str_arg(args, "sql")) else {
                return tool_err("Missing required arguments 'db' and 'sql'.");
            };
            let Some(db_cfg) = cfg.databases.iter().find(|d| d.name == db_name) else {
                return tool_err(&format!("Database '{db_name}' is not configured in jujilin.yaml."));
            };
            let watch = str_vec_arg(args, "watch_tables");
            match db::run_db_dry_run(root, db_cfg, &sql, &watch) {
                Ok(report) => {
                    if let Some(ref id) = run_id_opt {
                        let _ = state::write_json(
                            &state::run_dir(root, id).join("db-dry-run.json"),
                            &report,
                        );
                    }
                    tool_ok(serde_json::to_value(report).unwrap_or(json!({})))
                }
                Err(e) => tool_err(&format!("{e:#}")),
            }
        }
        "jujilin_search_memory" => {
            let symbols = str_vec_arg(args, "symbols");
            let files = str_vec_arg(args, "files");
            let modules = str_vec_arg(args, "modules");
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(5) as usize;
            match memory::query_memory(root, &symbols, &files, &modules, run_id_opt.as_deref(), limit) {
                Ok(hits) => tool_ok(json!({ "matches": hits })),
                Err(e) => tool_err(&format!("{e:#}")),
            }
        }
        "jujilin_record_edge_case" => {
            let Some(run_id) = run_id_opt else {
                return tool_err("No active run found.");
            };
            let (Some(id), Some(title), Some(scenario), Some(mitigation)) = (
                str_arg(args, "id"),
                str_arg(args, "title"),
                str_arg(args, "scenario"),
                str_arg(args, "mitigation"),
            ) else {
                return tool_err("Missing required fields: id, title, scenario, mitigation.");
            };
            let rdir = state::run_dir(root, &run_id);
            let Ok(mut dossier) = state::read_json::<Dossier>(&rdir.join("dossier.json")) else {
                return tool_err(&format!("dossier.json missing for run '{run_id}'."));
            };
            let ec = EdgeCase {
                id: id.clone(),
                title,
                scenario,
                mitigation,
                context: str_arg(args, "context").unwrap_or_default(),
                example: str_arg(args, "example").unwrap_or_default(),
                expected_behavior: str_arg(args, "expected_behavior").unwrap_or_default(),
                status: str_arg(args, "status").unwrap_or_else(|| "needs_human_check".to_string()),
                ..Default::default()
            };
            dossier.edge_cases.retain(|e| e.id != id);
            dossier.edge_cases.push(ec);
            if let Err(e) = state::write_json(&rdir.join("dossier.json"), &dossier) {
                return tool_err(&format!("{e:#}"));
            }
            tool_ok(json!({ "recorded": id, "run_id": run_id }))
        }
        other => tool_err(&format!("Unknown tool '{other}'.")),
    }
}

/// Process a single JSON-RPC 2.0 MCP message. Returns `None` for notifications.
pub fn handle_jsonrpc_message(root: &Path, raw: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {e}") }
            }));
        }
    };

    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let id = req.get("id").cloned();

    // Notifications have no `id`.
    if method.starts_with("notifications/") || id.is_none() {
        return None;
    }
    let id = id.unwrap();

    let result = match method {
        "initialize" => json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": {
                "name": "jujilin",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools_manifest() }),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(json!({}));
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            call_tool(root, name, &args)
        }
        other => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {other}") }
            }));
        }
    };

    Some(json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_initialize_list_and_db_permission_denial() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("jujilin.yaml"),
            r#"
project:
  name: "erp"
databases:
  - name: "stage"
    engine: "sqlite"
    dsn: "stage.db"
    permissions:
      access_mode: "read_only"
      denied_tables: ["secrets"]
"#,
        )
        .unwrap();

        let init = handle_jsonrpc_message(
            root,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        )
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "jujilin");

        assert!(
            handle_jsonrpc_message(
                root,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            )
            .is_none()
        );

        let list = handle_jsonrpc_message(
            root,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        )
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 8);

        let perms = handle_jsonrpc_message(
            root,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"jujilin_get_db_permissions","arguments":{}}}"#,
        )
        .unwrap();
        assert_eq!(perms["result"]["isError"], false);
        assert!(
            perms["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("read_only")
        );

        let denied = handle_jsonrpc_message(
            root,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"jujilin_db_query","arguments":{"db":"stage","sql":"DROP TABLE orders"}}}"#,
        )
        .unwrap();
        assert_eq!(denied["result"]["isError"], true);
        assert!(
            denied["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("denied")
        );
    }
}
