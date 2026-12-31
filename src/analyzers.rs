use std::collections::BTreeSet;
use std::path::Path;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SqlFinding {
    pub repo: String,
    pub path: String,
    pub line: usize,
    /// "trigger" | "foreign_key" | "check_constraint" | "view" | "materialized_view" | "stored_proc" | "proc_call" | "write_update" | "write_insert" | "write_delete" | "write_merge"
    pub kind: String,
    pub entity: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContractFinding {
    pub repo: String,
    pub path: String,
    pub line: usize,
    /// "openapi" | "proto" | "graphql" | "http_route" | "event_bus"
    pub kind: String,
    pub symbol: String,
    pub snippet: String,
}

/// Pre-compiled regexes for single-pass structural analysis across large repos.
pub struct AnalyzerSet {
    multiline_sql_rules: Vec<(String, String, Regex)>, // (symbol, kind, regex)
    singleline_sql_rules: Vec<(String, String, Regex)>,
    http_route_re: Regex,
    event_bus_re: Regex,
    proto_decl_re: Regex,
    graphql_decl_re: Regex,
    openapi_re: Regex,
    symbol_res: Vec<(String, Regex)>,
}

impl AnalyzerSet {
    pub fn compile(symbols: &[String], as_regex: bool) -> Self {
        let mut multiline_sql_rules = Vec::new();
        let mut singleline_sql_rules = Vec::new();
        let mut symbol_res = Vec::new();

        for sym in symbols {
            let pat = if as_regex {
                sym.clone()
            } else {
                regex::escape(sym)
            };
            if let Ok(re) = RegexBuilder::new(&pat).case_insensitive(true).build() {
                symbol_res.push((sym.clone(), re));
            }

            let q = r#"[`"'\[\s]*"#;
            let end = r#"(?:[`"'\]]|\b|\s|[(),;=]|$)"#;

            // Multi-line SQL DDL rules (evaluated over a 4-line sliding window).
            let multi_patterns: [(&str, String); 4] = [
                (
                    "trigger",
                    format!(r"(?is)\bCREATE\s+(?:OR\s+REPLACE\s+)?TRIGGER\b[\s\S]{{0,180}}?\bON\s+(?:\w+\.)?{q}{pat}{end}"),
                ),
                (
                    "stored_proc",
                    format!(
                        r"(?is)\bCREATE\s+(?:OR\s+REPLACE\s+)?(?:PROCEDURE|PROC|FUNCTION|PACKAGE(?:\s+BODY)?)\b[\s\S]{{0,180}}?{pat}{end}"
                    ),
                ),
                (
                    "materialized_view",
                    format!(r"(?is)\bCREATE\s+(?:OR\s+REPLACE\s+)?MATERIALIZED\s+VIEW\b[\s\S]{{0,180}}?{pat}{end}"),
                ),
                (
                    "view",
                    format!(r"(?is)\bCREATE\s+(?:OR\s+REPLACE\s+)?VIEW\b[\s\S]{{0,180}}?{pat}{end}"),
                ),
            ];
            for (kind, sql_pat) in multi_patterns {
                if let Ok(re) = Regex::new(&sql_pat) {
                    multiline_sql_rules.push((sym.clone(), kind.to_string(), re));
                }
            }

            // Single-line SQL & stored procedure call/write rules.
            let single_patterns: [(&str, String); 7] = [
                (
                    "proc_call",
                    format!(r"(?i)\b(?:EXEC|EXECUTE|CALL|PERFORM)\s+(?:\[?\w+\]?\.)?{q}{pat}{end}"),
                ),
                (
                    "foreign_key",
                    format!(r"(?i)\bREFERENCES\s+(?:\w+\.)?{q}{pat}{end}"),
                ),
                (
                    "check_constraint",
                    format!(r"(?i)\bCHECK\s*\([^)]*{pat}{end}"),
                ),
                (
                    "write_merge",
                    format!(r"(?i)\bMERGE\s+INTO\s+(?:\w+\.)?{q}{pat}{end}"),
                ),
                (
                    "write_update",
                    format!(r"(?i)\bUPDATE\s+(?:\w+\.)?{q}{pat}{end}"),
                ),
                (
                    "write_insert",
                    format!(r"(?i)\bINSERT\s+INTO\s+(?:\w+\.)?{q}{pat}{end}"),
                ),
                (
                    "write_delete",
                    format!(r"(?i)\bDELETE\s+FROM\s+(?:\w+\.)?{q}{pat}{end}"),
                ),
            ];
            for (kind, sql_pat) in single_patterns {
                if let Ok(re) = Regex::new(&sql_pat) {
                    singleline_sql_rules.push((sym.clone(), kind.to_string(), re));
                }
            }
        }

        Self {
            multiline_sql_rules,
            singleline_sql_rules,
            http_route_re: Regex::new(
                r"(?i)(@(Get|Post|Put|Patch|Delete)Mapping\b|\b(router|app)\.(get|post|put|patch|delete)\s*\(|\bRoute::(get|post|put|patch|delete)\s*\(|#\[(get|post|put|patch|delete)\s*\()",
            )
            .expect("valid http_route_re"),
            event_bus_re: Regex::new(
                r"(?i)\b(emit|publish|subscribe|dispatch|on_event|kafka|rabbit)\s*[\(:]|topic\s*[:=]",
            )
            .expect("valid event_bus_re"),
            proto_decl_re: Regex::new(r"^\s*(rpc|message|service)\s+\w+")
                .expect("valid proto_decl_re"),
            graphql_decl_re: Regex::new(r"^\s*(type|input|mutation|query|subscription)\s+\w+")
                .expect("valid graphql_decl_re"),
            openapi_re: Regex::new(r#"(?i)(openapi|swagger|paths:|operationId:|"\s*/[a-z0-9_/\-{}]+")"#)
                .expect("valid openapi_re"),
            symbol_res,
        }
    }

    /// Analyze a full file using a 4-line sliding window for multi-line SQL DDL
    /// and line-by-line analysis for writes, procedure calls, and contracts.
    pub fn analyze_file(
        &self,
        repo: &str,
        rel_path: &str,
        content: &str,
        sql_out: &mut Vec<SqlFinding>,
        contract_out: &mut Vec<ContractFinding>,
    ) {
        let lines: Vec<&str> = content.lines().collect();
        let mut seen_sql = BTreeSet::<(usize, String)>::new();

        for i in 0..lines.len() {
            let line = lines[i];
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let line_num = i + 1;
            let snippet: String = trimmed.chars().take(200).collect();

            // Multi-line SQL DDL check starting at lines starting with CREATE.
            if trimmed
                .get(..6)
                .is_some_and(|p| p.eq_ignore_ascii_case("create"))
            {
                let end_idx = (i + 4).min(lines.len());
                let window = lines[i..end_idx].join(" ");
                for (sym, kind, re) in &self.multiline_sql_rules {
                    if re.is_match(&window) && seen_sql.insert((line_num, kind.clone())) {
                        sql_out.push(SqlFinding {
                            repo: repo.to_string(),
                            path: rel_path.to_string(),
                            line: line_num,
                            kind: kind.clone(),
                            entity: sym.clone(),
                            snippet: snippet.clone(),
                        });
                        break;
                    }
                }
            }

            // Single-line SQL writes, procedure calls, FK, CHECK.
            for (sym, kind, re) in &self.singleline_sql_rules {
                if re.is_match(line) && seen_sql.insert((line_num, kind.clone())) {
                    sql_out.push(SqlFinding {
                        repo: repo.to_string(),
                        path: rel_path.to_string(),
                        line: line_num,
                        kind: kind.clone(),
                        entity: sym.clone(),
                        snippet: snippet.clone(),
                    });
                    break;
                }
            }

            // Contract findings (only when line mentions a tracked symbol).
            self.analyze_contract_line(repo, rel_path, line_num, line, &snippet, contract_out);
        }
    }

    pub fn analyze_line(
        &self,
        repo: &str,
        rel_path: &str,
        line_num: usize,
        line: &str,
        sql_out: &mut Vec<SqlFinding>,
        contract_out: &mut Vec<ContractFinding>,
    ) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let snippet: String = trimmed.chars().take(200).collect();

        let mut matched = false;
        for (sym, kind, re) in &self.multiline_sql_rules {
            if re.is_match(line) {
                sql_out.push(SqlFinding {
                    repo: repo.to_string(),
                    path: rel_path.to_string(),
                    line: line_num,
                    kind: kind.clone(),
                    entity: sym.clone(),
                    snippet: snippet.clone(),
                });
                matched = true;
                break;
            }
        }
        if !matched {
            for (sym, kind, re) in &self.singleline_sql_rules {
                if re.is_match(line) {
                    sql_out.push(SqlFinding {
                        repo: repo.to_string(),
                        path: rel_path.to_string(),
                        line: line_num,
                        kind: kind.clone(),
                        entity: sym.clone(),
                        snippet: snippet.clone(),
                    });
                    break;
                }
            }
        }

        self.analyze_contract_line(repo, rel_path, line_num, line, &snippet, contract_out);
    }

    fn analyze_contract_line(
        &self,
        repo: &str,
        rel_path: &str,
        line_num: usize,
        line: &str,
        snippet: &str,
        contract_out: &mut Vec<ContractFinding>,
    ) {
        let matched_sym = self
            .symbol_res
            .iter()
            .find(|(_, re)| re.is_match(line))
            .map(|(sym, _)| sym);

        let Some(sym) = matched_sym else {
            return;
        };

        let lower_path = rel_path.to_ascii_lowercase();
        let ext = Path::new(&lower_path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");

        let kind = if ext == "proto" && self.proto_decl_re.is_match(line) {
            Some("proto")
        } else if (ext == "graphql" || ext == "gql") && self.graphql_decl_re.is_match(line) {
            Some("graphql")
        } else if (lower_path.contains("openapi") || lower_path.contains("swagger"))
            && (ext == "yaml" || ext == "yml" || ext == "json")
            && self.openapi_re.is_match(line)
        {
            Some("openapi")
        } else if self.http_route_re.is_match(line) {
            Some("http_route")
        } else if self.event_bus_re.is_match(line) {
            Some("event_bus")
        } else {
            None
        };

        if let Some(k) = kind {
            contract_out.push(ContractFinding {
                repo: repo.to_string(),
                path: rel_path.to_string(),
                line: line_num,
                kind: k.to_string(),
                symbol: sym.clone(),
                snippet: snippet.to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_multiline_triggers_procs_exec_and_merge() {
        let set = AnalyzerSet::compile(&["orders".to_string(), "sp_recalc_orders".to_string()], false);
        let sql_file = "\
CREATE TRIGGER trg_orders_audit
AFTER UPDATE
ON orders
BEGIN
  EXEC sp_recalc_orders;
END;
CREATE PROC dbo.sp_recalc_orders AS
BEGIN
  MERGE INTO orders AS t USING src AS s ON t.id = s.id;
END;
";
        let mut sql = Vec::new();
        let mut contracts = Vec::new();
        set.analyze_file("primary", "db/procs.sql", sql_file, &mut sql, &mut contracts);

        assert!(sql.iter().any(|f| f.kind == "trigger" && f.line == 1));
        assert!(sql.iter().any(|f| f.kind == "proc_call" && f.line == 5));
        assert!(sql.iter().any(|f| f.kind == "stored_proc" && f.line == 7));
        assert!(sql.iter().any(|f| f.kind == "write_merge" && f.line == 9));
    }

    #[test]
    fn detects_proto_http_and_event_contracts() {
        let set = AnalyzerSet::compile(&["Order".to_string(), "orders".to_string()], false);
        let mut sql = Vec::new();
        let mut contracts = Vec::new();

        set.analyze_line(
            "ext",
            "api/orders.proto",
            8,
            "  rpc UpdateOrder(OrderRequest) returns (Order);",
            &mut sql,
            &mut contracts,
        );
        set.analyze_line(
            "primary",
            "src/routes.ts",
            14,
            "router.patch('/api/orders/:id', updateOrderHandler);",
            &mut sql,
            &mut contracts,
        );
        set.analyze_line(
            "primary",
            "src/events.ts",
            30,
            "eventBus.publish('orders.updated', payload);",
            &mut sql,
            &mut contracts,
        );

        assert_eq!(contracts.len(), 3);
        assert_eq!(contracts[0].kind, "proto");
        assert_eq!(contracts[1].kind, "http_route");
        assert_eq!(contracts[2].kind, "event_bus");
    }
}
