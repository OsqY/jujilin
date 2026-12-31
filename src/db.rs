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
}
