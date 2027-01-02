use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::config::DatabaseConfig;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DbObject {
    pub database: String,
    pub engine: String,
    #[serde(default)]
    pub schema: String,
    /// "trigger" | "stored_procedure" | "function" | "package" | "view" | "materialized_view" | "foreign_key" | "check_constraint" | "index"
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub parent_table: String,
    #[serde(default)]
    pub matched_symbols: Vec<String>,
    #[serde(default)]
    pub definition: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LiveDbReport {
    pub generated_at: String,
    pub databases_inspected: usize,
    #[serde(default)]
    pub cache_hits: usize,
    #[serde(default)]
    pub symbols: Vec<String>,
    #[serde(default)]
    pub objects: Vec<DbObject>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDbUri {
    pub scheme: String,
    pub user: Option<String>,
    pub password: Option<String>,
    pub host: String,
    pub port: Option<String>,
    pub database: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbInvocation {
    pub program: String,
    pub args: Vec<String>,
    /// Secrets are passed via child environment variables (e.g. MYSQL_PWD, SQLCMDPASSWORD) rather than CLI args.
    pub env_overrides: Vec<(String, String)>,
    pub stdin_sql: Option<String>,
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Parse standard database URIs (`scheme://[user[:pass]@]host[:port][/database][?query]`).
pub fn parse_db_uri(dsn: &str) -> Option<ParsedDbUri> {
    let (scheme, rest) = dsn.trim().split_once("://")?;
    let authority_and_path = rest.split('?').next().unwrap_or(rest);
    let (authority, database) = match authority_and_path.split_once('/') {
        Some((a, d)) if !d.is_empty() => (a, Some(percent_decode(d))),
        Some((a, _)) => (a, None),
        None => (authority_and_path, None),
    };

    let (creds, host_port) = match authority.rsplit_once('@') {
        Some((c, hp)) => (Some(c), hp),
        None => (None, authority),
    };
    if host_port.is_empty() {
        return None;
    }

    let (user, password) = match creds {
        Some(c) => match c.split_once(':') {
            Some((u, p)) => (
                (!u.is_empty()).then(|| percent_decode(u)),
                (!p.is_empty()).then(|| percent_decode(p)),
            ),
            None => ((!c.is_empty()).then(|| percent_decode(c)), None),
        },
        None => (None, None),
    };

    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() && p.chars().all(|ch| ch.is_ascii_digit()) => {
            (h.to_string(), Some(p.to_string()))
        }
        _ => (host_port.to_string(), None),
    };

    Some(ParsedDbUri {
        scheme: scheme.to_ascii_lowercase(),
        user,
        password,
        host,
        port,
        database,
    })
}

/// Build a native CLI invocation for each database engine, keeping credentials out of CLI args where supported.
pub fn build_cli_invocation(engine: &str, dsn: &str, sql: &str) -> Result<DbInvocation> {
    let eng = engine.to_ascii_lowercase();
    match eng.as_str() {
        "sqlite" | "sqlite3" => Ok(DbInvocation {
            program: "sqlite3".to_string(),
            args: vec![
                "-readonly".to_string(),
                "-json".to_string(),
                dsn.to_string(),
                sql.to_string(),
            ],
            env_overrides: Vec::new(),
            stdin_sql: None,
        }),
        "postgres" | "postgresql" | "pg" => Ok(DbInvocation {
            program: "psql".to_string(),
            args: vec![
                dsn.to_string(),
                "-AtF".to_string(),
                "\t".to_string(),
                "-v".to_string(),
                "ON_ERROR_STOP=1".to_string(),
                "-c".to_string(),
                sql.to_string(),
            ],
            env_overrides: Vec::new(),
            stdin_sql: None,
        }),
        "mysql" | "mariadb" => {
            let mut args = vec![
                "--batch".to_string(),
                "--raw".to_string(),
                "--skip-column-names".to_string(),
            ];
            let mut env_overrides = Vec::new();
            if let Some(uri) = parse_db_uri(dsn) {
                args.push("-h".to_string());
                args.push(uri.host);
                if let Some(port) = uri.port {
                    args.push("-P".to_string());
                    args.push(port);
                }
                if let Some(user) = uri.user {
                    args.push("-u".to_string());
                    args.push(user);
                }
                if let Some(pw) = uri.password {
                    env_overrides.push(("MYSQL_PWD".to_string(), pw));
                }
                if let Some(db) = uri.database {
                    args.push(db);
                }
            } else {
                args.push(dsn.to_string());
            }
            args.push("-e".to_string());
            args.push(sql.to_string());
            Ok(DbInvocation {
                program: "mysql".to_string(),
                args,
                env_overrides,
                stdin_sql: None,
            })
        }
        "mssql" | "sqlserver" => {
            let mut args = vec![
                "-C".to_string(),
                "-h".to_string(),
                "-1".to_string(),
                "-W".to_string(),
                "-s".to_string(),
                "\t".to_string(),
            ];
            let mut env_overrides = Vec::new();
            if let Some(uri) = parse_db_uri(dsn) {
                let server = match uri.port {
                    Some(p) => format!("{},{p}", uri.host),
                    None => uri.host,
                };
                args.push("-S".to_string());
                args.push(server);
                if let Some(db) = uri.database {
                    args.push("-d".to_string());
                    args.push(db);
                }
                if let Some(user) = uri.user {
                    args.push("-U".to_string());
                    args.push(user);
                } else {
                    args.push("-E".to_string());
                }
                if let Some(pw) = uri.password {
                    env_overrides.push(("SQLCMDPASSWORD".to_string(), pw));
                }
            } else {
                args.push("-S".to_string());
                args.push(dsn.to_string());
                args.push("-E".to_string());
            }
            args.push("-Q".to_string());
            args.push(sql.to_string());
            Ok(DbInvocation {
                program: "sqlcmd".to_string(),
                args,
                env_overrides,
                stdin_sql: None,
            })
        }
        "oracle" => {
            let connect_str = if let Some(uri) = parse_db_uri(dsn) {
                let auth = match (uri.user, uri.password) {
                    (Some(u), Some(p)) => format!("{u}/{p}@"),
                    (Some(u), None) => format!("{u}@"),
                    _ => String::new(),
                };
                let port = uri.port.unwrap_or_else(|| "1521".to_string());
                let svc = uri.database.unwrap_or_default();
                format!("{auth}{}:{port}/{svc}", uri.host)
            } else {
                dsn.to_string()
            };
            let stdin_sql = format!(
                "SET HEADING OFF FEEDBACK OFF PAGESIZE 0 LINESIZE 32767 COLSEP '\t' TRIMSPOOL ON;\n{sql}\nEXIT;\n"
            );
            Ok(DbInvocation {
                program: "sqlplus".to_string(),
                args: vec!["-S".to_string(), "-L".to_string(), connect_str],
                env_overrides: Vec::new(),
                stdin_sql: Some(stdin_sql),
            })
        }
        _ => anyhow::bail!("Unsupported database engine '{engine}'"),
    }
}

/// Strictly read-only SQL introspection queries per engine.
pub fn build_engine_queries(engine: &str, schemas: &[String]) -> Vec<(&'static str, String)> {
    let schema_filter = |col: &str| -> String {
        if schemas.is_empty() {
            String::new()
        } else {
            let quoted: Vec<String> = schemas
                .iter()
                .map(|s| format!("'{}'", s.replace('\'', "''")))
                .collect();
            format!(" AND {col} IN ({})", quoted.join(", "))
        }
    };

    match engine.to_ascii_lowercase().as_str() {
        "sqlite" | "sqlite3" => vec![(
            "sqlite_master",
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE sql IS NOT NULL AND type IN ('table','trigger','view','index') ORDER BY type, name;".to_string(),
        )],
        "postgres" | "postgresql" | "pg" => {
            let sf_n = schema_filter("n.nspname");
            let sf_v = schema_filter("schemaname");
            vec![
                (
                    "stored_procedure",
                    format!(
                        "SELECT n.nspname, CASE p.prokind WHEN 'p' THEN 'stored_procedure' ELSE 'function' END, p.proname, '', replace(replace(pg_get_functiondef(p.oid), E'\\n', ' '), E'\\t', ' ') FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname NOT IN ('pg_catalog','information_schema'){sf_n};"
                    ),
                ),
                (
                    "trigger",
                    format!(
                        "SELECT n.nspname, 'trigger', t.tgname, c.relname, replace(replace(pg_get_triggerdef(t.oid), E'\\n', ' '), E'\\t', ' ') FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE NOT t.tgisinternal{sf_n};"
                    ),
                ),
                (
                    "view",
                    format!(
                        "SELECT schemaname, 'view', viewname, '', replace(replace(definition, E'\\n', ' '), E'\\t', ' ') FROM pg_views WHERE schemaname NOT IN ('pg_catalog','information_schema'){sf_v};"
                    ),
                ),
                (
                    "materialized_view",
                    format!(
                        "SELECT schemaname, 'materialized_view', matviewname, '', replace(replace(definition, E'\\n', ' '), E'\\t', ' ') FROM pg_matviews WHERE schemaname NOT IN ('pg_catalog','information_schema'){sf_v};"
                    ),
                ),
                (
                    "constraint",
                    format!(
                        "SELECT n.nspname, CASE con.contype WHEN 'f' THEN 'foreign_key' ELSE 'check_constraint' END, con.conname, c.relname, replace(replace(pg_get_constraintdef(con.oid), E'\\n', ' '), E'\\t', ' ') FROM pg_constraint con JOIN pg_class c ON c.oid = con.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE con.contype IN ('f','c'){sf_n};"
                    ),
                ),
            ]
        }
        "mysql" | "mariadb" => {
            let sf = schema_filter("ROUTINE_SCHEMA");
            let sf_t = schema_filter("TRIGGER_SCHEMA");
            let sf_v = schema_filter("TABLE_SCHEMA");
            vec![
                (
                    "stored_procedure",
                    format!(
                        "SELECT ROUTINE_SCHEMA, IF(ROUTINE_TYPE='PROCEDURE','stored_procedure','function'), ROUTINE_NAME, '', REPLACE(REPLACE(COALESCE(ROUTINE_DEFINITION,''),'\\n',' '),'\\t',' ') FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA NOT IN ('mysql','sys','information_schema','performance_schema'){sf};"
                    ),
                ),
                (
                    "trigger",
                    format!(
                        "SELECT TRIGGER_SCHEMA, 'trigger', TRIGGER_NAME, EVENT_OBJECT_TABLE, REPLACE(REPLACE(COALESCE(ACTION_STATEMENT,''),'\\n',' '),'\\t',' ') FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA NOT IN ('mysql','sys','information_schema','performance_schema'){sf_t};"
                    ),
                ),
                (
                    "view",
                    format!(
                        "SELECT TABLE_SCHEMA, 'view', TABLE_NAME, '', REPLACE(REPLACE(COALESCE(VIEW_DEFINITION,''),'\\n',' '),'\\t',' ') FROM information_schema.VIEWS WHERE TABLE_SCHEMA NOT IN ('mysql','sys','information_schema','performance_schema'){sf_v};"
                    ),
                ),
                (
                    "foreign_key",
                    format!(
                        "SELECT k.TABLE_SCHEMA, 'foreign_key', k.CONSTRAINT_NAME, k.TABLE_NAME, CONCAT('FOREIGN KEY (',k.COLUMN_NAME,') REFERENCES ',k.REFERENCED_TABLE_NAME,'(',k.REFERENCED_COLUMN_NAME,') ON DELETE ',r.DELETE_RULE,' ON UPDATE ',r.UPDATE_RULE) FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r ON r.CONSTRAINT_SCHEMA=k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME=k.CONSTRAINT_NAME WHERE k.REFERENCED_TABLE_NAME IS NOT NULL{sf_v};"
                    ),
                ),
            ]
        }
        "mssql" | "sqlserver" => vec![
            (
                "module",
                "SET NOCOUNT ON; SELECT s.name, CASE o.type WHEN 'P' THEN 'stored_procedure' WHEN 'TR' THEN 'trigger' WHEN 'V' THEN 'view' ELSE 'function' END, o.name, ISNULL(OBJECT_NAME(o.parent_object_id),''), REPLACE(REPLACE(ISNULL(m.definition,''), CHAR(13)+CHAR(10), ' '), CHAR(9), ' ') FROM sys.objects o JOIN sys.schemas s ON s.schema_id=o.schema_id LEFT JOIN sys.sql_modules m ON m.object_id=o.object_id WHERE o.type IN ('P','FN','IF','TF','TR','V') AND o.is_ms_shipped=0;".to_string(),
            ),
            (
                "foreign_key",
                "SET NOCOUNT ON; SELECT OBJECT_SCHEMA_NAME(fk.parent_object_id), 'foreign_key', fk.name, OBJECT_NAME(fk.parent_object_id), 'REFERENCES '+OBJECT_NAME(fk.referenced_object_id)+' ON DELETE '+fk.delete_referential_action_desc+' ON UPDATE '+fk.update_referential_action_desc FROM sys.foreign_keys fk;".to_string(),
            ),
        ],
        "oracle" => vec![
            (
                "source",
                "SELECT owner, CASE type WHEN 'PACKAGE BODY' THEN 'package' WHEN 'PROCEDURE' THEN 'stored_procedure' ELSE LOWER(type) END, name, '', REPLACE(text, CHR(10), ' ') FROM all_source WHERE owner NOT IN ('SYS','SYSTEM','XDB','MDSYS','CTXSYS');".to_string(),
            ),
            (
                "trigger",
                "SELECT owner, 'trigger', trigger_name, table_name, trigger_type || ' ' || triggering_event || ' ON ' || table_name FROM all_triggers WHERE owner NOT IN ('SYS','SYSTEM');".to_string(),
            ),
        ],
        _ => Vec::new(),
    }
}

/// Resolve CLI binary name for a database engine.
pub fn cli_binary_for_engine(engine: &str) -> Option<&'static str> {
    match engine.to_ascii_lowercase().as_str() {
        "sqlite" | "sqlite3" => Some("sqlite3"),
        "postgres" | "postgresql" | "pg" => Some("psql"),
        "mysql" | "mariadb" => Some("mysql"),
        "mssql" | "sqlserver" => Some("sqlcmd"),
        "oracle" => Some("sqlplus"),
        _ => None,
    }
}

fn matched_symbols_in(haystack: &str, symbols: &[String]) -> Vec<String> {
    if symbols.is_empty() {
        return Vec::new();
    }
    let lower = haystack.to_lowercase();
    symbols
        .iter()
        .filter(|s| lower.contains(&s.to_lowercase()))
        .cloned()
        .collect()
}

/// Parse tab-delimited rows (`schema\tkind\tname\tparent_table\tdefinition`) emitted by Postgres/MySQL/MSSQL/Oracle adapters.
pub fn parse_tsv_objects(
    database: &str,
    engine: &str,
    raw: &str,
    symbols: &[String],
    include_all: bool,
) -> Vec<DbObject> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(5, '\t').collect();
        if parts.len() < 4 {
            continue;
        }
        let schema = parts[0].trim().to_string();
        let kind = parts[1].trim().to_string();
        let name = parts[2].trim().to_string();
        let parent_table = parts[3].trim().to_string();
        let definition = parts.get(4).copied().unwrap_or("").trim().to_string();

        let hay = format!("{schema}.{name} {parent_table} {definition}");
        let matched = matched_symbols_in(&hay, symbols);
        if include_all || symbols.is_empty() || !matched.is_empty() {
            out.push(DbObject {
                database: database.to_string(),
                engine: engine.to_string(),
                schema,
                kind,
                name,
                parent_table,
                matched_symbols: matched,
                definition: truncate_def(&definition, 1200),
            });
        }
    }
    out
}

/// Parse `sqlite3 -json` output from `sqlite_master`, extracting triggers, views, indexes, FK cascades, and CHECK constraints.
pub fn parse_sqlite_json(
    database: &str,
    raw: &str,
    symbols: &[String],
    include_all: bool,
) -> Result<Vec<DbObject>> {
    let rows: Vec<serde_json::Value> = if raw.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(raw).context("Failed to parse sqlite3 JSON output")?
    };

    let fk_re = Regex::new(
        r#"(?i)(FOREIGN\s+KEY\s*\([^)]+\)\s*REFERENCES\s+[\w."`'\[\]]+(?:\s*\([^)]+\))?(?:\s+ON\s+(?:DELETE|UPDATE)\s+(?:CASCADE|SET\s+NULL|SET\s+DEFAULT|RESTRICT|NO\s+ACTION))*)"#,
    )
    .expect("valid fk_re");
    let check_re = Regex::new(r"(?i)(CHECK\s*\([^)]+\))").expect("valid check_re");

    let mut out = Vec::new();
    for row in rows {
        let obj_type = row["type"].as_str().unwrap_or("");
        let name = row["name"].as_str().unwrap_or("").to_string();
        let tbl_name = row["tbl_name"].as_str().unwrap_or("").to_string();
        let sql = row["sql"].as_str().unwrap_or("").trim().to_string();

        if obj_type == "table" {
            for (idx, cap) in fk_re.captures_iter(&sql).enumerate() {
                let def = cap[1].trim().to_string();
                let hay = format!("{tbl_name} {def}");
                let matched = matched_symbols_in(&hay, symbols);
                if include_all || symbols.is_empty() || !matched.is_empty() {
                    out.push(DbObject {
                        database: database.to_string(),
                        engine: "sqlite".to_string(),
                        schema: "main".to_string(),
                        kind: "foreign_key".to_string(),
                        name: format!("{tbl_name}_fk_{}", idx + 1),
                        parent_table: tbl_name.clone(),
                        matched_symbols: matched,
                        definition: def,
                    });
                }
            }
            for (idx, cap) in check_re.captures_iter(&sql).enumerate() {
                let def = cap[1].trim().to_string();
                let hay = format!("{tbl_name} {def}");
                let matched = matched_symbols_in(&hay, symbols);
                if include_all || symbols.is_empty() || !matched.is_empty() {
                    out.push(DbObject {
                        database: database.to_string(),
                        engine: "sqlite".to_string(),
                        schema: "main".to_string(),
                        kind: "check_constraint".to_string(),
                        name: format!("{tbl_name}_chk_{}", idx + 1),
                        parent_table: tbl_name.clone(),
                        matched_symbols: matched,
                        definition: def,
                    });
                }
            }
        } else {
            let hay = format!("{name} {tbl_name} {sql}");
            let matched = matched_symbols_in(&hay, symbols);
            if include_all || symbols.is_empty() || !matched.is_empty() {
                out.push(DbObject {
                    database: database.to_string(),
                    engine: "sqlite".to_string(),
                    schema: "main".to_string(),
                    kind: obj_type.to_string(),
                    name,
                    parent_table: tbl_name,
                    matched_symbols: matched,
                    definition: truncate_def(&sql, 1200),
                });
            }
        }
    }

    Ok(out)
}

fn truncate_def(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}…")
    }
}

/// Resolve DSN from direct value or environment variable name (never persisted in reports!).
pub fn resolve_dsn(cfg: &DatabaseConfig) -> Result<String> {
    if let Some(d) = cfg.dsn.as_deref().filter(|s| !s.trim().is_empty()) {
        return Ok(d.to_string());
    }
    if let Some(env_name) = cfg.dsn_env.as_deref().filter(|s| !s.trim().is_empty()) {
        return std::env::var(env_name).with_context(|| {
            format!(
                "Database '{}': environment variable '{env_name}' is not set",
                cfg.name
            )
        });
    }
    anyhow::bail!(
        "Database '{}': set either `dsn` or `dsn_env` (or pass --dsn / --dsn-env)",
        cfg.name
    )
}

fn execute_invocation(inv: &DbInvocation) -> Result<std::process::Output> {
    let mut cmd = Command::new(&inv.program);
    cmd.args(&inv.args).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in &inv.env_overrides {
        cmd.env(k, v);
    }
    if let Some(sql) = &inv.stdin_sql {
        cmd.stdin(Stdio::piped());
        let mut child = cmd.spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(sql.as_bytes());
        }
        Ok(child.wait_with_output()?)
    } else {
        Ok(cmd.output()?)
    }
}

/// Inspect one or more configured databases using strictly read-only CLI queries.
/// Credentials / DSNs are NEVER written into the returned `LiveDbReport`.
pub fn inspect_databases(
    base_dir: &Path,
    databases: &[DatabaseConfig],
    symbols: &[String],
    include_all: bool,
) -> LiveDbReport {
    inspect_databases_cached(base_dir, databases, symbols, include_all, 0, true)
}

/// Cached read-only database introspection with configurable TTL (in seconds).
/// Never caches DSN or credentials—only object DDL metadata.
pub fn inspect_databases_cached(
    base_dir: &Path,
    databases: &[DatabaseConfig],
    symbols: &[String],
    include_all: bool,
    ttl_secs: u64,
    refresh: bool,
) -> LiveDbReport {
    let mut report = LiveDbReport {
        generated_at: chrono::Utc::now().to_rfc3339(),
        databases_inspected: 0,
        cache_hits: 0,
        symbols: symbols.to_vec(),
        objects: Vec::new(),
        warnings: Vec::new(),
    };

    for db in databases {
        let perm = evaluate_db_permission(db, DbOperation::Inspect, None, &[]);
        if !perm.allowed {
            report.warnings.push(format!(
                "Database '{}': introspection blocked by permissions ({})",
                db.name,
                perm.reasons.join("; ")
            ));
            continue;
        }
        let engine = db.engine.to_ascii_lowercase();

        // Check TTL cache first unless refresh requested.
        if !refresh
            && ttl_secs > 0
            && let Some(cached) = crate::cache::load_db_cache(base_dir, &db.name, ttl_secs)
        {
            report.databases_inspected += 1;
            report.cache_hits += 1;
            for mut obj in cached.objects {
                let hay = format!("{} {} {} {}", obj.schema, obj.name, obj.parent_table, obj.definition);
                let matched = matched_symbols_in(&hay, symbols);
                if include_all || symbols.is_empty() || !matched.is_empty() {
                    obj.matched_symbols = matched;
                    report.objects.push(obj);
                }
            }
            continue;
        }

        let Some(bin) = cli_binary_for_engine(&engine) else {
            report
                .warnings
                .push(format!("Unsupported DB engine '{}' for '{}'", db.engine, db.name));
            continue;
        };

        let raw_dsn = match resolve_dsn(db) {
            Ok(d) => d,
            Err(e) => {
                report.warnings.push(format!("{e}"));
                continue;
            }
        };

        let effective_dsn = if matches!(engine.as_str(), "sqlite" | "sqlite3") {
            let p = Path::new(&raw_dsn);
            if p.is_absolute() {
                raw_dsn
            } else {
                base_dir.join(p).to_string_lossy().to_string()
            }
        } else {
            raw_dsn
        };

        let queries = build_engine_queries(&engine, &db.schemas);
        if queries.is_empty() {
            report
                .warnings
                .push(format!("No introspection queries defined for engine '{engine}'"));
            continue;
        }

        let mut db_succeeded = false;
        let mut raw_db_objects: Vec<DbObject> = Vec::new();
        for (qname, sql) in queries {
            let inv = match build_cli_invocation(&engine, &effective_dsn, &sql) {
                Ok(i) => i,
                Err(e) => {
                    report.warnings.push(format!("{e}"));
                    break;
                }
            };

            let out = match execute_invocation(&inv) {
                Ok(o) => o,
                Err(e) => {
                    report.warnings.push(format!(
                        "Database '{}' ({engine}): failed to run `{bin}` ({e}). Is `{bin}` installed on PATH?",
                        db.name
                    ));
                    break;
                }
            };

            if !out.status.success() {
                let err_txt = crate::scanner::decode_bytes_lossy(&out.stderr);
                report.warnings.push(format!(
                    "Database '{}' query '{qname}' failed: {}",
                    db.name,
                    err_txt.trim()
                ));
                continue;
            }

            db_succeeded = true;
            let stdout = crate::scanner::decode_bytes_lossy(&out.stdout);
            let parsed_all = if matches!(engine.as_str(), "sqlite" | "sqlite3") {
                match parse_sqlite_json(&db.name, &stdout, symbols, true) {
                    Ok(objs) => objs,
                    Err(e) => {
                        report.warnings.push(format!("{e}"));
                        Vec::new()
                    }
                }
            } else {
                parse_tsv_objects(&db.name, &engine, &stdout, symbols, true)
            };

            for obj in &parsed_all {
                if include_all || symbols.is_empty() || !obj.matched_symbols.is_empty() {
                    report.objects.push(obj.clone());
                }
            }
            raw_db_objects.extend(parsed_all);
        }

        if db_succeeded {
            report.databases_inspected += 1;
            if ttl_secs > 0 {
                let _ = crate::cache::save_db_cache(base_dir, &db.name, &engine, &raw_db_objects);
            }
        }
    }

    report
        .objects
        .sort_by(|a, b| (&a.database, &a.kind, &a.schema, &a.name).cmp(&(&b.database, &b.kind, &b.schema, &b.name)));
    report
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbOperation {
    Inspect,
    Query,
    DryRun,
    Write,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DbPermissionDecision {
    pub allowed: bool,
    pub effective_mode: String,
    pub sql_kind: String,
    pub touched_tables: Vec<String>,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbQueryResult {
    pub database: String,
    pub engine: String,
    pub row_count: usize,
    pub truncated: bool,
    pub rows: Vec<serde_json::Value>,
    pub raw_output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DbRowChange {
    pub row_index: usize,
    pub before: serde_json::Value,
    pub after: serde_json::Value,
    pub changed_columns: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DbDryRunTableDiff {
    pub table: String,
    pub before_count: usize,
    pub after_count: usize,
    pub inserted: Vec<serde_json::Value>,
    pub deleted: Vec<serde_json::Value>,
    pub modified: Vec<DbRowChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbDryRunReport {
    pub generated_at: String,
    pub database: String,
    pub engine: String,
    pub sql: String,
    pub rolled_back: bool,
    pub watched_tables: Vec<String>,
    pub table_diffs: Vec<DbDryRunTableDiff>,
    pub warnings: Vec<String>,
}

/// Strip SQL line/block comments and single-quoted string literals so permission checks
/// cannot be bypassed or fooled by literal text.
fn sanitize_sql_for_analysis(sql: &str) -> String {
    let bytes = sql.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let mut i = 0usize;
    while i < bytes.len() {
        // Line comment --
        if bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        // Block comment /* ... */
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
            continue;
        }
        // Single-quoted string literal '...'
        if bytes[i] == b'\'' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(" '' ");
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out.to_ascii_uppercase()
}

fn extract_sql_tables(sanitized_upper: &str) -> Vec<String> {
    let re = Regex::new(
        r#"\b(?:FROM|JOIN|INTO|UPDATE|TABLE|TRUNCATE)\s+(?:ONLY\s+)?([A-Za-z_][A-Za-z0-9_.\[\]`"]*)"#,
    )
    .expect("valid table regex");
    let mut tables = Vec::new();
    for cap in re.captures_iter(sanitized_upper) {
        let raw = cap[1]
            .trim_matches(|c| matches!(c, '"' | '`' | '[' | ']' | ';'))
            .to_ascii_lowercase();
        if raw.is_empty()
            || matches!(
                raw.as_str(),
                "select" | "where" | "set" | "values" | "if" | "exists" | "not"
            )
        {
            continue;
        }
        if !tables.contains(&raw) {
            tables.push(raw);
        }
    }
    tables
}

fn classify_sql_kind(sanitized_upper: &str) -> &'static str {
    let trimmed = sanitized_upper.trim();
    if trimmed.is_empty() {
        return "empty";
    }
    let has_kw = |kw: &str| {
        Regex::new(&format!(r"\b{kw}\b"))
            .map(|r| r.is_match(trimmed))
            .unwrap_or(false)
    };
    if has_kw("COMMIT")
        || trimmed.contains("END TRANSACTION")
        || trimmed.contains("END WORK")
    {
        return "tx_commit";
    }
    if has_kw("DROP")
        || has_kw("ALTER")
        || has_kw("CREATE")
        || has_kw("TRUNCATE")
        || has_kw("GRANT")
        || has_kw("REVOKE")
    {
        return "ddl";
    }
    if has_kw("EXEC") || has_kw("EXECUTE") || has_kw("CALL") {
        return "stored_proc";
    }
    if has_kw("INSERT")
        || has_kw("UPDATE")
        || has_kw("DELETE")
        || has_kw("MERGE")
        || has_kw("REPLACE")
    {
        return "dml";
    }
    if trimmed.starts_with("SELECT")
        || trimmed.starts_with("WITH")
        || trimmed.starts_with("EXPLAIN")
        || trimmed.starts_with("SHOW")
        || trimmed.starts_with("PRAGMA")
        || trimmed.starts_with("DESCRIBE")
    {
        return "select";
    }
    "unknown"
}

fn table_matches_pattern(table: &str, pattern: &str) -> bool {
    let t = table.trim().to_ascii_lowercase();
    let p = pattern.trim().to_ascii_lowercase();
    if t == p {
        return true;
    }
    let t_short = t.rsplit('.').next().unwrap_or(&t);
    let p_short = p.rsplit('.').next().unwrap_or(&p);
    t_short == p_short && !p.contains('.')
}

/// Evaluate whether `op` (and optional `sql` / `extra_tables`) is allowed under `db.permissions`.
pub fn evaluate_db_permission(
    db: &DatabaseConfig,
    op: DbOperation,
    sql: Option<&str>,
    extra_tables: &[String],
) -> DbPermissionDecision {
    let perms = &db.permissions;
    let mode_raw = perms.access_mode.trim().to_ascii_lowercase();
    let effective_mode = if mode_raw.is_empty() {
        "read_only".to_string()
    } else {
        mode_raw
    };

    let mut reasons = Vec::new();
    let mut touched_tables: Vec<String> = extra_tables
        .iter()
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();

    let sql_kind = if let Some(raw_sql) = sql {
        let sanitized = sanitize_sql_for_analysis(raw_sql);
        for tbl in extract_sql_tables(&sanitized) {
            if !touched_tables.contains(&tbl) {
                touched_tables.push(tbl);
            }
        }
        classify_sql_kind(&sanitized).to_string()
    } else {
        "metadata".to_string()
    };

    if effective_mode == "deny" {
        reasons.push("Database access_mode is 'deny'; all interactions are blocked.".to_string());
        return DbPermissionDecision {
            allowed: false,
            effective_mode,
            sql_kind,
            touched_tables,
            reasons,
        };
    }

    match op {
        DbOperation::Inspect => {
            if !matches!(
                effective_mode.as_str(),
                "metadata_only" | "read_only" | "dry_run_rollback" | "read_write"
            ) {
                reasons.push(format!("Unknown access_mode '{effective_mode}'."));
            }
        }
        DbOperation::Query => {
            if effective_mode == "metadata_only" {
                reasons.push("access_mode 'metadata_only' forbids executing SQL queries.".to_string());
            }
            if !perms.allow_select {
                reasons.push("permissions.allow_select is false.".to_string());
            }
            match sql_kind.as_str() {
                "select" => {}
                "tx_commit" => reasons.push("Explicit COMMIT/END TRANSACTION is forbidden in query mode.".to_string()),
                "ddl" => reasons.push("DDL statements are forbidden in query mode.".to_string()),
                "dml" => reasons.push("DML statements are forbidden in query mode (use `dry-run` with allow_dry_run + allow_dml).".to_string()),
                "stored_proc" => {
                    if !perms.allow_stored_proc_exec {
                        reasons.push("Stored procedure execution blocked (permissions.allow_stored_proc_exec is false).".to_string());
                    }
                }
                _ => reasons.push(format!("SQL statement kind '{sql_kind}' is not allowed in query mode.")),
            }
        }
        DbOperation::DryRun => {
            if !matches!(effective_mode.as_str(), "dry_run_rollback" | "read_write") {
                reasons.push(format!(
                    "Dry-run requires access_mode 'dry_run_rollback' or 'read_write' (current: '{effective_mode}')."
                ));
            }
            if !perms.allow_dry_run {
                reasons.push("permissions.allow_dry_run is false; enable only on staging/dev databases.".to_string());
            }
            match sql_kind.as_str() {
                "tx_commit" => reasons.push("Explicit COMMIT/END TRANSACTION is forbidden during shadow dry-run.".to_string()),
                "ddl" => {
                    if !perms.allow_ddl {
                        reasons.push("DDL statements blocked (permissions.allow_ddl is false).".to_string());
                    }
                }
                "dml" => {
                    if !perms.allow_dml {
                        reasons.push("DML statements blocked (permissions.allow_dml is false).".to_string());
                    }
                }
                "stored_proc" => {
                    if !perms.allow_stored_proc_exec {
                        reasons.push("Stored procedure execution blocked (permissions.allow_stored_proc_exec is false).".to_string());
                    }
                }
                "select" => {}
                _ => reasons.push(format!("SQL statement kind '{sql_kind}' is not allowed in dry-run mode.")),
            }
        }
        DbOperation::Write => {
            if effective_mode != "read_write" {
                reasons.push(format!(
                    "Write requires access_mode 'read_write' (current: '{effective_mode}')."
                ));
            }
            match sql_kind.as_str() {
                "ddl" if !perms.allow_ddl => reasons.push("permissions.allow_ddl is false.".to_string()),
                "dml" if !perms.allow_dml => reasons.push("permissions.allow_dml is false.".to_string()),
                "stored_proc" if !perms.allow_stored_proc_exec => {
                    reasons.push("permissions.allow_stored_proc_exec is false.".to_string());
                }
                _ => {}
            }
        }
    }

    // Table allowlist / denylist checks.
    for tbl in &touched_tables {
        if perms.denied_tables.iter().any(|p| table_matches_pattern(tbl, p)) {
            reasons.push(format!(
                "Table '{tbl}' is blocked by permissions.denied_tables."
            ));
        } else if !perms.allowed_tables.is_empty()
            && !perms.allowed_tables.iter().any(|p| table_matches_pattern(tbl, p))
        {
            reasons.push(format!(
                "Table '{tbl}' is not in permissions.allowed_tables."
            ));
        }
    }

    DbPermissionDecision {
        allowed: reasons.is_empty(),
        effective_mode,
        sql_kind,
        touched_tables,
        reasons,
    }
}

fn is_safe_table_identifier(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
}

fn resolve_effective_dsn(base_dir: &Path, db: &DatabaseConfig) -> Result<String> {
    let raw_dsn = resolve_dsn(db)?;
    let engine = db.engine.to_ascii_lowercase();
    if matches!(engine.as_str(), "sqlite" | "sqlite3") {
        let p = Path::new(&raw_dsn);
        if p.is_absolute() {
            Ok(raw_dsn)
        } else {
            Ok(base_dir.join(p).to_string_lossy().to_string())
        }
    } else {
        Ok(raw_dsn)
    }
}

/// Execute a permission-checked read-only SQL query against `db`.
pub fn run_db_query(base_dir: &Path, db: &DatabaseConfig, sql: &str) -> Result<DbQueryResult> {
    let decision = evaluate_db_permission(db, DbOperation::Query, Some(sql), &[]);
    if !decision.allowed {
        anyhow::bail!(
            "DB query denied on '{}': {}",
            db.name,
            decision.reasons.join("; ")
        );
    }

    let engine = db.engine.to_ascii_lowercase();
    let effective_dsn = resolve_effective_dsn(base_dir, db)?;
    let inv = build_cli_invocation(&engine, &effective_dsn, sql)?;
    let out = execute_invocation(&inv)?;
    if !out.status.success() {
        let err_txt = crate::scanner::decode_bytes_lossy(&out.stderr);
        anyhow::bail!("DB query failed on '{}': {}", db.name, err_txt.trim());
    }

    let raw_output = crate::scanner::decode_bytes_lossy(&out.stdout);
    let max_rows = db.permissions.max_rows.max(1);
    let (mut rows, truncated) = if matches!(engine.as_str(), "sqlite" | "sqlite3") {
        let trimmed = raw_output.trim();
        if trimmed.is_empty() {
            (Vec::new(), false)
        } else {
            let parsed: Vec<serde_json::Value> = serde_json::from_str(trimmed)
                .unwrap_or_else(|_| {
                    trimmed
                        .lines()
                        .map(|l| serde_json::Value::String(l.to_string()))
                        .collect()
                });
            let trunc = parsed.len() > max_rows;
            (parsed, trunc)
        }
    } else {
        let lines: Vec<serde_json::Value> = raw_output
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::Value::String(l.to_string()))
            .collect();
        let trunc = lines.len() > max_rows;
        (lines, trunc)
    };
    rows.truncate(max_rows);

    Ok(DbQueryResult {
        database: db.name.clone(),
        engine,
        row_count: rows.len(),
        truncated,
        rows,
        raw_output: raw_output.into_owned(),
    })
}

fn diff_table_rows(
    table: &str,
    before: &[serde_json::Value],
    after: &[serde_json::Value],
) -> DbDryRunTableDiff {
    let before_has_id = before
        .first()
        .and_then(|v| v.as_object())
        .is_some_and(|m| m.contains_key("id"));
    let after_has_id = after
        .first()
        .and_then(|v| v.as_object())
        .is_some_and(|m| m.contains_key("id"));

    let mut inserted = Vec::new();
    let mut deleted = Vec::new();
    let mut modified = Vec::new();

    if before_has_id && after_has_id && (!before.is_empty() || !after.is_empty()) {
        let mut bmap = std::collections::BTreeMap::<String, (usize, &serde_json::Value)>::new();
        for (idx, row) in before.iter().enumerate() {
            if let Some(id_val) = row.get("id") {
                bmap.insert(id_val.to_string(), (idx, row));
            }
        }
        let mut seen = std::collections::BTreeSet::<String>::new();
        for row in after {
            if let Some(id_val) = row.get("id") {
                let key = id_val.to_string();
                seen.insert(key.clone());
                if let Some((bidx, brow)) = bmap.get(&key) {
                    if *brow != row {
                        let mut changed_columns = Vec::new();
                        if let (Some(bo), Some(ao)) = (brow.as_object(), row.as_object()) {
                            for (k, av) in ao {
                                if bo.get(k) != Some(av) {
                                    changed_columns.push(k.clone());
                                }
                            }
                            for k in bo.keys() {
                                if !ao.contains_key(k) && !changed_columns.contains(k) {
                                    changed_columns.push(k.clone());
                                }
                            }
                        }
                        modified.push(DbRowChange {
                            row_index: *bidx,
                            before: (*brow).clone(),
                            after: row.clone(),
                            changed_columns,
                        });
                    }
                } else {
                    inserted.push(row.clone());
                }
            } else {
                inserted.push(row.clone());
            }
        }
        for (k, (_, brow)) in bmap {
            if !seen.contains(&k) {
                deleted.push(brow.clone());
            }
        }
    } else {
        let common = before.len().min(after.len());
        for idx in 0..common {
            if before[idx] != after[idx] {
                let mut changed_columns = Vec::new();
                if let (Some(bo), Some(ao)) = (before[idx].as_object(), after[idx].as_object()) {
                    for (k, av) in ao {
                        if bo.get(k) != Some(av) {
                            changed_columns.push(k.clone());
                        }
                    }
                }
                modified.push(DbRowChange {
                    row_index: idx,
                    before: before[idx].clone(),
                    after: after[idx].clone(),
                    changed_columns,
                });
            }
        }
        if after.len() > common {
            inserted.extend(after[common..].iter().cloned());
        }
        if before.len() > common {
            deleted.extend(before[common..].iter().cloned());
        }
    }

    DbDryRunTableDiff {
        table: table.to_string(),
        before_count: before.len(),
        after_count: after.len(),
        inserted,
        deleted,
        modified,
    }
}

/// Extract JSON arrays emitted after a marker string in sqlite3 `.mode json` output.
/// Empty SELECT results produce no output in sqlite3 `.mode json`, so if the next
/// JSON array itself contains a `_jujilin_marker`, return an empty Vec.
fn parse_sqlite_marked_rows(stdout: &str, marker: &str) -> Vec<serde_json::Value> {
    let needle = format!("\"{marker}\"");
    let Some(pos) = stdout.find(&needle) else {
        return Vec::new();
    };
    let after_marker = &stdout[pos..];
    let Some(end_marker_arr) = after_marker.find(']') else {
        return Vec::new();
    };
    let rest = after_marker[end_marker_arr + 1..].trim_start();
    if !rest.starts_with('[') {
        return Vec::new();
    }
    let Some(end_arr) = rest.find(']') else {
        return Vec::new();
    };
    let slice = &rest[..=end_arr];
    if slice.contains("_jujilin_marker") {
        return Vec::new();
    }
    serde_json::from_str::<Vec<serde_json::Value>>(slice).unwrap_or_default()
}

/// Execute a candidate SQL statement inside an explicit transaction (`BEGIN ... ROLLBACK`),
/// capturing before/after row snapshots across watched tables (including trigger/FK side effects).
pub fn run_db_dry_run(
    base_dir: &Path,
    db: &DatabaseConfig,
    sql: &str,
    watch_tables: &[String],
) -> Result<DbDryRunReport> {
    let decision = evaluate_db_permission(db, DbOperation::DryRun, Some(sql), watch_tables);
    if !decision.allowed {
        anyhow::bail!(
            "DB dry-run denied on '{}': {}",
            db.name,
            decision.reasons.join("; ")
        );
    }

    let tables: Vec<String> = if watch_tables.is_empty() {
        decision.touched_tables.clone()
    } else {
        watch_tables
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect()
    };
    if tables.is_empty() {
        anyhow::bail!("Dry-run requires at least one watched table (pass --watch-table <table>).");
    }
    for t in &tables {
        if !is_safe_table_identifier(t) {
            anyhow::bail!("Unsafe table identifier '{t}' in dry-run.");
        }
    }

    let engine = db.engine.to_ascii_lowercase();
    let effective_dsn = resolve_effective_dsn(base_dir, db)?;
    let max_rows = db.permissions.max_rows.max(1);
    let candidate = sql.trim().trim_end_matches(';');

    let mut warnings = Vec::new();
    if decision.sql_kind == "stored_proc" {
        warnings.push(
            "Stored procedures may perform implicit commits or external side effects that cannot be rolled back."
                .to_string(),
        );
    }

    let table_diffs = match engine.as_str() {
        "sqlite" | "sqlite3" => {
            let mut script = String::new();
            script.push_str(".bail on\n");
            script.push_str("PRAGMA foreign_keys = ON;\n");
            script.push_str("BEGIN IMMEDIATE;\n");
            script.push_str(".mode json\n");
            for t in &tables {
                script.push_str(&format!(
                    "SELECT '__JUJILIN_BEFORE_{t}__' AS _jujilin_marker;\nSELECT * FROM {t} LIMIT {max_rows};\n"
                ));
            }
            script.push_str(candidate);
            script.push_str(";\n");
            for t in &tables {
                script.push_str(&format!(
                    "SELECT '__JUJILIN_AFTER_{t}__' AS _jujilin_marker;\nSELECT * FROM {t} LIMIT {max_rows};\n"
                ));
            }
            script.push_str("ROLLBACK;\n");

            let inv = DbInvocation {
                program: "sqlite3".to_string(),
                args: vec![effective_dsn],
                env_overrides: Vec::new(),
                stdin_sql: Some(script),
            };
            let out = execute_invocation(&inv)?;
            if !out.status.success() {
                let err_txt = crate::scanner::decode_bytes_lossy(&out.stderr);
                anyhow::bail!(
                    "SQLite dry-run failed (transaction rolled back): {}",
                    err_txt.trim()
                );
            }
            let stdout = crate::scanner::decode_bytes_lossy(&out.stdout);
            tables
                .iter()
                .map(|t| {
                    let before = parse_sqlite_marked_rows(&stdout, &format!("__JUJILIN_BEFORE_{t}__"));
                    let after = parse_sqlite_marked_rows(&stdout, &format!("__JUJILIN_AFTER_{t}__"));
                    diff_table_rows(t, &before, &after)
                })
                .collect()
        }
        "postgres" | "postgresql" | "pg" => {
            let mut script = String::new();
            script.push_str("\\set ON_ERROR_STOP on\n");
            script.push_str("BEGIN;\n");
            for t in &tables {
                script.push_str(&format!(
                    "SELECT '__JUJILIN_BEFORE_{t}__';\nSELECT row_to_json(t) FROM {t} t LIMIT {max_rows};\n"
                ));
            }
            script.push_str(candidate);
            script.push_str(";\n");
            for t in &tables {
                script.push_str(&format!(
                    "SELECT '__JUJILIN_AFTER_{t}__';\nSELECT row_to_json(t) FROM {t} t LIMIT {max_rows};\n"
                ));
            }
            script.push_str("ROLLBACK;\n");

            let inv = DbInvocation {
                program: "psql".to_string(),
                args: vec![effective_dsn, "-At".to_string(), "-v".to_string(), "ON_ERROR_STOP=1".to_string()],
                env_overrides: Vec::new(),
                stdin_sql: Some(script),
            };
            let out = execute_invocation(&inv)?;
            if !out.status.success() {
                let err_txt = crate::scanner::decode_bytes_lossy(&out.stderr);
                anyhow::bail!(
                    "Postgres dry-run failed (transaction rolled back): {}",
                    err_txt.trim()
                );
            }
            let stdout = crate::scanner::decode_bytes_lossy(&out.stdout);
            let collect_after = |marker: &str| -> Vec<serde_json::Value> {
                let mut active = false;
                let mut rows = Vec::new();
                for line in stdout.lines() {
                    let tr = line.trim();
                    if tr == marker {
                        active = true;
                        continue;
                    }
                    if active && tr.starts_with("__JUJILIN_") {
                        break;
                    }
                    if active && tr.starts_with('{')
                        && let Ok(v) = serde_json::from_str::<serde_json::Value>(tr)
                    {
                        rows.push(v);
                    }
                }
                rows
            };
            tables
                .iter()
                .map(|t| {
                    let before = collect_after(&format!("__JUJILIN_BEFORE_{t}__"));
                    let after = collect_after(&format!("__JUJILIN_AFTER_{t}__"));
                    diff_table_rows(t, &before, &after)
                })
                .collect()
        }
        other => anyhow::bail!(
            "Shadow transaction dry-run currently supports sqlite and postgres (got '{other}')."
        ),
    };

    Ok(DbDryRunReport {
        generated_at: chrono::Utc::now().to_rfc3339(),
        database: db.name.clone(),
        engine,
        sql: candidate.to_string(),
        rolled_back: true,
        watched_tables: tables,
        table_diffs,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_secure_cli_invocations_for_mysql_mssql_oracle() {
        let mysql = build_cli_invocation(
            "mysql",
            "mysql://reader:s%40cret@db.internal:3307/erp_db",
            "SELECT 1;",
        )
        .unwrap();
        assert_eq!(mysql.program, "mysql");
        assert!(mysql.args.contains(&"db.internal".to_string()));
        assert!(mysql.args.contains(&"3307".to_string()));
        assert!(mysql.args.contains(&"reader".to_string()));
        assert!(mysql.args.contains(&"erp_db".to_string()));
        assert!(!mysql.args.iter().any(|a| a.contains("s@cret")));
        assert_eq!(
            mysql.env_overrides,
            vec![("MYSQL_PWD".to_string(), "s@cret".to_string())]
        );

        let mssql = build_cli_invocation(
            "mssql",
            "sqlserver://sa:toppass@sql.corp:1433/Billing",
            "SELECT 1;",
        )
        .unwrap();
        assert_eq!(mssql.program, "sqlcmd");
        assert!(mssql.args.contains(&"sql.corp,1433".to_string()));
        assert!(mssql.args.contains(&"Billing".to_string()));
        assert!(!mssql.args.iter().any(|a| a.contains("toppass")));
        assert!(!mssql.args.iter().any(|a| a == "-i"));
        assert_eq!(
            mssql.env_overrides,
            vec![("SQLCMDPASSWORD".to_string(), "toppass".to_string())]
        );

        let oracle = build_cli_invocation(
            "oracle",
            "oracle://ro_user:opw@ora.corp:1521/ORCL",
            "SELECT 1 FROM dual;",
        )
        .unwrap();
        assert_eq!(oracle.program, "sqlplus");
        assert!(oracle.stdin_sql.as_deref().unwrap().contains("EXIT;"));
        assert!(oracle.args.contains(&"ro_user/opw@ora.corp:1521/ORCL".to_string()));
    }

    #[test]
    fn parses_postgres_tsv_stored_procedures_and_triggers() {
        let raw = "public\tstored_procedure\tsp_recalc_order\t\tCREATE PROCEDURE public.sp_recalc_order() BEGIN UPDATE orders SET total=0; END\npublic\ttrigger\ttrg_orders_audit\torders\tCREATE TRIGGER trg_orders_audit AFTER UPDATE ON orders\npublic\tview\tv_unrelated\t\tSELECT 1 FROM users\n";
        let objs = parse_tsv_objects("erp_pg", "postgres", raw, &["orders".to_string()], false);
        assert_eq!(objs.len(), 2);
        assert_eq!(objs[0].kind, "stored_procedure");
        assert_eq!(objs[0].name, "sp_recalc_order");
        assert_eq!(objs[1].kind, "trigger");
        assert_eq!(objs[1].parent_table, "orders");
    }

    #[test]
    fn parses_sqlite_json_triggers_views_and_fk_cascades() {
        let raw = r#"[
          {"type":"table","name":"order_items","tbl_name":"order_items","sql":"CREATE TABLE order_items (id INT, order_id INT, FOREIGN KEY (order_id) REFERENCES orders(id) ON DELETE CASCADE, CHECK (order_id > 0))"},
          {"type":"trigger","name":"trg_orders_upd","tbl_name":"orders","sql":"CREATE TRIGGER trg_orders_upd AFTER UPDATE ON orders BEGIN SELECT 1; END"},
          {"type":"view","name":"v_orders","tbl_name":"v_orders","sql":"CREATE VIEW v_orders AS SELECT * FROM orders"}
        ]"#;
        let objs = parse_sqlite_json("local.db", raw, &["orders".to_string()], false).unwrap();
        assert!(objs.iter().any(|o| o.kind == "foreign_key" && o.definition.contains("CASCADE")));
        assert!(objs.iter().any(|o| o.kind == "trigger" && o.name == "trg_orders_upd"));
        assert!(objs.iter().any(|o| o.kind == "view" && o.name == "v_orders"));
    }

    #[test]
    fn evaluates_granular_db_permissions() {
        let mut db = DatabaseConfig {
            name: "erp_stage".to_string(),
            engine: "sqlite".to_string(),
            dsn: Some("stage.db".to_string()),
            dsn_env: None,
            schemas: Vec::new(),
            permissions: crate::config::DatabasePermissions::default(),
        };

        // Default read_only allows SELECT, blocks DML/DDL/COMMIT/dry-run.
        assert!(evaluate_db_permission(&db, DbOperation::Inspect, None, &[]).allowed);
        assert!(evaluate_db_permission(&db, DbOperation::Query, Some("SELECT * FROM orders"), &[]).allowed);
        assert!(!evaluate_db_permission(&db, DbOperation::Query, Some("UPDATE orders SET total = 0"), &[]).allowed);
        assert!(!evaluate_db_permission(&db, DbOperation::Query, Some("DROP TABLE orders"), &[]).allowed);
        assert!(!evaluate_db_permission(&db, DbOperation::DryRun, Some("UPDATE orders SET total = 0"), &[]).allowed);

        // denied_tables blocks even SELECT.
        db.permissions.denied_tables = vec!["payroll".to_string()];
        assert!(!evaluate_db_permission(&db, DbOperation::Query, Some("SELECT * FROM payroll"), &[]).allowed);
        assert!(!evaluate_db_permission(&db, DbOperation::Query, Some("SELECT * FROM dbo.payroll"), &[]).allowed);

        // dry_run_rollback allows DML dry-run when allow_dry_run + allow_dml, still blocks COMMIT & DDL.
        db.permissions.access_mode = "dry_run_rollback".to_string();
        db.permissions.allow_dry_run = true;
        db.permissions.allow_dml = true;
        assert!(evaluate_db_permission(&db, DbOperation::DryRun, Some("UPDATE orders SET status = 'paid'"), &[]).allowed);
        assert!(!evaluate_db_permission(&db, DbOperation::DryRun, Some("UPDATE orders SET status='x'; COMMIT;"), &[]).allowed);
        assert!(!evaluate_db_permission(&db, DbOperation::DryRun, Some("DROP TABLE orders"), &[]).allowed);

        // deny blocks everything including Inspect.
        db.permissions.access_mode = "deny".to_string();
        assert!(!evaluate_db_permission(&db, DbOperation::Inspect, None, &[]).allowed);

        // metadata_only allows Inspect, blocks Query.
        db.permissions.access_mode = "metadata_only".to_string();
        assert!(evaluate_db_permission(&db, DbOperation::Inspect, None, &[]).allowed);
        assert!(!evaluate_db_permission(&db, DbOperation::Query, Some("SELECT 1"), &[]).allowed);
    }
}
