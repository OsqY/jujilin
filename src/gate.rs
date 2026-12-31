use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::cli::{HookProtocol, Stage};
use crate::config::{JujilinConfig, find_project_root};
use crate::diff;
use crate::schema;
use crate::state::{self, Approval, Dossier, RenderMeta, Scope, compute_run_hash};
use crate::verify::VerificationRecord;

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PreToolUseInput {
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub workspace_paths: Vec<String>,
    #[serde(default)]
    pub tool_call: Option<ToolCallPayload>,
    /// Claude Code native `PreToolUse` payload field.
    #[serde(default, alias = "tool_name")]
    pub tool_name: Option<String>,
    /// Claude Code native `PreToolUse` payload field.
    #[serde(default, alias = "tool_input")]
    pub tool_input: Option<serde_json::Value>,
}

impl PreToolUseInput {
    fn effective_tool_call(&self) -> Option<(&str, &serde_json::Value)> {
        static EMPTY_OBJ: OnceLock<serde_json::Value> = OnceLock::new();
        if let Some(tc) = self.tool_call.as_ref() {
            return Some((tc.name.as_str(), &tc.args));
        }
        if let Some(name) = self.tool_name.as_deref() {
            let args = self
                .tool_input
                .as_ref()
                .unwrap_or_else(|| EMPTY_OBJ.get_or_init(|| serde_json::json!({})));
            return Some((name, args));
        }
        None
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallPayload {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub args: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StopHookInput {
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub workspace_paths: Vec<String>,
    #[serde(default, alias = "stop_hook_active")]
    pub continuation_active: bool,
    #[serde(default)]
    pub termination_reason: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HookDecision {
    pub decision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl HookDecision {
    pub fn allow() -> Self {
        Self {
            decision: "allow".to_string(),
            reason: None,
        }
    }

    pub fn deny(reason: impl Into<String>) -> Self {
        Self {
            decision: "deny".to_string(),
            reason: Some(reason.into()),
        }
    }

    pub fn cont(reason: impl Into<String>) -> Self {
        Self {
            decision: "continue".to_string(),
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ShellSafety {
    Safe,
    Mutating(&'static str),
}

fn is_shell_tool(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "run_command" | "bash" | "shell" | "execute_command"
    )
}

fn extract_shell_command(args: &serde_json::Value) -> Option<String> {
    for key in ["CommandLine", "command", "cmd"] {
        if let Some(s) = args.get(key).and_then(|v| v.as_str()) {
            return Some(s.to_string());
        }
    }
    None
}

/// Classify whether a shell command may mutate workspace source files.
/// Allows read-only commands, `jujilin ...`, stderr/null redirections (`2>&1`, `>/dev/null`),
/// and writes targeting strictly `.jujilin/`.
pub fn classify_shell_command(cmd: &str) -> ShellSafety {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return ShellSafety::Safe;
    }

    // Strip harmless redirections so `2>&1`, `>/dev/null`, and Windows `>NUL` never trigger false positives.
    static SAFE_REDIR_RE: OnceLock<Regex> = OnceLock::new();
    let safe_redir_re = SAFE_REDIR_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:\d*>&\d+|>>?\s*(?:/dev/null|NUL)\b)").expect("valid safe_redir_re")
    });
    let cleaned = safe_redir_re.replace_all(trimmed, " ").to_string();

    // Allow pure `jujilin` invocations if no mutating redirection remains.
    let is_jujilin_only = (cleaned.starts_with("jujilin ") || cleaned == "jujilin")
        && !cleaned.contains("&&")
        && !cleaned.contains("||")
        && !cleaned.contains(';');
    if is_jujilin_only && !cleaned.contains('>') {
        return ShellSafety::Safe;
    }

    // Check output redirection (`>` or `>>`) targeting something outside `.jujilin/`.
    static REDIR_RE: OnceLock<Regex> = OnceLock::new();
    let redir_re = REDIR_RE.get_or_init(|| Regex::new(r">>\s*(\S+)|>\s*(\S+)").expect("valid redir_re"));
    for cap in redir_re.captures_iter(&cleaned) {
        let target = cap
            .get(1)
            .or_else(|| cap.get(2))
            .map(|m| m.as_str().trim_matches(|c| c == '"' || c == '\''))
            .unwrap_or("");
        if !is_jujilin_internal_path(target) {
            return ShellSafety::Mutating("output redirection outside .jujilin/");
        }
    }

    // Check `tee` targeting something outside `.jujilin/`.
    static TEE_RE: OnceLock<Regex> = OnceLock::new();
    let tee_re = TEE_RE.get_or_init(|| {
        Regex::new(r"(?i)\btee\s+(?:-[a-z]+\s+)*(\S+)").expect("valid tee_re")
    });
    for cap in tee_re.captures_iter(&cleaned) {
        let target = cap[1].trim_matches(|c| c == '"' || c == '\'');
        if !is_jujilin_internal_path(target) {
            return ShellSafety::Mutating("tee write outside .jujilin/");
        }
    }

    static MUTATING_RES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let checks = MUTATING_RES.get_or_init(|| {
        [
            (
                r"(?i)\b(?:sed|perl|ruby)\s+(?:[^|;&]*\s)?-i\b",
                "in-place file edit",
            ),
            (
                r"(?i)\b(?:rm|mv|cp|chmod|chown|touch|truncate|dd|patch)\b",
                "mutating filesystem command",
            ),
            (
                r"(?i)\b(?:Set-Content|Add-Content|Out-File|Remove-Item|Move-Item|Copy-Item)\b",
                "mutating PowerShell command",
            ),
            (
                r"(?i)\bgit\s+(?:apply|checkout|restore|reset|clean|rm|mv)\b",
                "mutating git command",
            ),
            (
                r#"(?i)\bpython3?\b.*open\s*\([^)]*['"][wa+]"#,
                "inline python file write",
            ),
            (
                r"(?i)\bnode\b.*(?:writeFile|appendFile)",
                "inline node file write",
            ),
            (r"(?i)\bcp\b|\binstall\s+-", "file copy/install command"),
        ]
        .into_iter()
        .map(|(pat, reason)| (Regex::new(pat).expect("valid mutating regex"), reason))
        .collect()
    });

    for (re, reason) in checks {
        if re.is_match(&cleaned) {
            return ShellSafety::Mutating(reason);
        }
    }

    ShellSafety::Safe
}

fn extract_target_path(args: &serde_json::Value) -> Option<String> {
    for key in [
        "Path",
        "path",
        "file_path",
        "filePath",
        "TargetFile",
        "target_file",
        "target",
    ] {
        if let Some(s) = args.get(key).and_then(|v| v.as_str()) {
            return Some(s.to_string());
        }
    }
    None
}

fn is_jujilin_internal_path(target: &str) -> bool {
    let normalized = target.replace('\\', "/");
    // Reject parent-traversal segments like `.jujilin/../src/app.rs` so they cannot bypass the gate.
    if normalized.split('/').any(|seg| seg == "..") {
        return false;
    }
    normalized.contains("/.jujilin/")
        || normalized.starts_with(".jujilin/")
        || normalized.ends_with("/.jujilin")
}

fn resolve_hook_root(cwd: Option<&str>, workspace_paths: &[String]) -> PathBuf {
    if let Some(c) = cwd {
        let p = Path::new(c);
        if p.exists() {
            return find_project_root(p);
        }
    }
    for ws in workspace_paths {
        let p = Path::new(ws);
        if p.exists() {
            return find_project_root(p);
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn normalize_rel_path(root: &Path, raw: &str) -> String {
    let p = Path::new(raw);
    let rel = if p.is_absolute() {
        p.strip_prefix(root).unwrap_or(p)
    } else {
        p
    };
    let s = rel.to_string_lossy().replace('\\', "/");
    s.trim_start_matches("./").to_string()
}

pub fn evaluate_pre_edit(input: &PreToolUseInput) -> HookDecision {
    let mut shell_reason: Option<&'static str> = None;
    let mut edit_target: Option<String> = None;
    if let Some((tc_name, tc_args)) = input.effective_tool_call() {
        if is_shell_tool(tc_name) {
            if let Some(cmd) = extract_shell_command(tc_args) {
                match classify_shell_command(&cmd) {
                    ShellSafety::Safe => return HookDecision::allow(),
                    ShellSafety::Mutating(why) => shell_reason = Some(why),
                }
            } else {
                return HookDecision::allow();
            }
        } else {
            let target = extract_target_path(tc_args);
            // Never deadlock the agent from writing dossier.json or state inside .jujilin/.
            if let Some(ref p) = target
                && is_jujilin_internal_path(p)
            {
                return HookDecision::allow();
            }
            edit_target = target;
        }
    }

    let root = resolve_hook_root(input.cwd.as_deref(), &input.workspace_paths);
    let config = JujilinConfig::load_optional(&root).unwrap_or_default();

    let active_run = match state::read_active_run(&root) {
        Ok(r) => r,
        Err(e) => {
            return HookDecision::deny(format!("[jujilin] Failed to read active run: {e}"));
        }
    };

    let Some(run_id) = active_run else {
        if config.strict_gate {
            return HookDecision::deny(
                "[jujilin] strict_gate is enabled and no active run exists. Run `jujilin init --task <id> --title \"...\"` first.",
            );
        }
        return HookDecision::allow();
    };

    let prefix = match shell_reason {
        Some(why) => format!("[jujilin] Shell mutation blocked ({why}) for run '{run_id}': "),
        None => format!("[jujilin] Pre-edit gate blocked for run '{run_id}': "),
    };

    let run_dir = state::run_dir(&root, &run_id);
    let scope: Scope = match state::read_json(&run_dir.join("scope.json")) {
        Ok(s) => s,
        Err(e) => return HookDecision::deny(format!("{prefix}Invalid scope.json: {e}")),
    };
    let dossier: Dossier = match state::read_json(&run_dir.join("dossier.json")) {
        Ok(d) => d,
        Err(e) => return HookDecision::deny(format!("{prefix}Invalid dossier.json: {e}")),
    };

    let errors = schema::validate_dossier(&scope, &dossier, Stage::PreEdit);
    if !errors.is_empty() {
        return HookDecision::deny(format!(
            "{prefix}dossier is incomplete ({}). Run `jujilin validate --stage pre-edit` for details.",
            errors[0]
        ));
    }

    let hash = match compute_run_hash(&scope, &dossier) {
        Ok(h) => h,
        Err(e) => return HookDecision::deny(format!("{prefix}Hashing error: {e}")),
    };

    let meta = state::read_optional_json::<RenderMeta>(&run_dir.join("render-meta.json"))
        .ok()
        .flatten();
    let html_ok = meta
        .as_ref()
        .and_then(|m| m.pre_edit_sha.as_deref())
        .is_some_and(|s| s == hash);
    if !html_ok {
        return HookDecision::deny(format!(
            "{prefix}Pre-edit HTML review is missing or stale. Run `jujilin render --stage pre-edit` first."
        ));
    }

    let approval = state::read_optional_json::<Approval>(&run_dir.join("approval.json"))
        .ok()
        .flatten();
    let approved = approval
        .as_ref()
        .is_some_and(|a| a.dossier_sha256 == hash);
    if !approved {
        return HookDecision::deny(format!(
            "{prefix}Not approved for hash {}. Present the pre-edit HTML book to the user and ask them to run `jujilin approve --run {run_id} --sha {}`.",
            &hash[..12],
            &hash[..12]
        ));
    }

    // Optional planned-files scope lock after approval.
    if config.enforce_planned_files
        && let Some(raw_target) = edit_target
    {
        let rel = normalize_rel_path(&root, &raw_target);
        let allowed = dossier.proposed_fix.files_to_modify.iter().any(|planned| {
            let p_norm = planned.replace('\\', "/");
            let p_clean = p_norm.trim_start_matches("./");
            rel == p_clean || rel.ends_with(&format!("/{p_clean}"))
        });
        if !allowed {
            return HookDecision::deny(format!(
                "[jujilin] Scope lock (enforce_planned_files=true): '{rel}' is not listed in dossier.proposed_fix.files_to_modify. Add it via `jujilin record fix --file {rel}`, re-render, and re-approve."
            ));
        }
    }

    HookDecision::allow()
}

pub fn evaluate_post_edit(input: &StopHookInput) -> HookDecision {
    if input.continuation_active {
        return HookDecision::allow();
    }
    if !input.termination_reason.is_empty() && input.termination_reason != "NO_TOOL_CALL" {
        return HookDecision::allow();
    }

    let root = resolve_hook_root(input.cwd.as_deref(), &input.workspace_paths);
    let Some(run_id) = state::read_active_run(&root).ok().flatten() else {
        return HookDecision::allow();
    };

    let run_dir = state::run_dir(&root, &run_id);
    let Ok(scope) = state::read_json::<Scope>(&run_dir.join("scope.json")) else {
        return HookDecision::allow();
    };
    let Ok(dossier) = state::read_json::<Dossier>(&run_dir.join("dossier.json")) else {
        return HookDecision::allow();
    };

    let Ok(diff_bundle) = diff::collect_diffs(&scope) else {
        return HookDecision::allow();
    };
    if !diff_bundle.has_non_state_changes {
        return HookDecision::allow();
    }

    // If `jujilin verify` has been used for this run, enforce that its result is fresh and passing.
    if let Some(ver) =
        state::read_optional_json::<VerificationRecord>(&run_dir.join("verification.json"))
            .ok()
            .flatten()
    {
        if !ver.all_passed {
            return HookDecision::cont(format!(
                "[jujilin] Latest `jujilin verify` run for '{run_id}' failed. Fix failures, re-run `jujilin verify`, and re-render `--stage final`."
            ));
        }
        if ver.diff_sha256 != diff_bundle.diff_sha256 {
            return HookDecision::cont(format!(
                "[jujilin] Code changed after the last `jujilin verify` run for '{run_id}'. Re-run `jujilin verify` and `jujilin render --stage final`."
            ));
        }
    }

    let errors = schema::validate_dossier(&scope, &dossier, Stage::Final);
    if !errors.is_empty() {
        return HookDecision::cont(format!(
            "[jujilin] Final verification incomplete for run '{run_id}' ({}). Update dossier.json to stage=\"final\", record passing verification evidence, and run `jujilin render --stage final`.",
            errors[0]
        ));
    }

    let Ok(hash) = compute_run_hash(&scope, &dossier) else {
        return HookDecision::allow();
    };
    let meta = state::read_optional_json::<RenderMeta>(&run_dir.join("render-meta.json"))
        .ok()
        .flatten();
    let final_matches = meta.as_ref().is_some_and(|m| {
        m.final_sha.as_deref() == Some(hash.as_str())
            && m.final_diff_sha.as_deref() == Some(diff_bundle.diff_sha256.as_str())
    });

    if !final_matches {
        return HookDecision::cont(format!(
            "[jujilin] Code diff or dossier changed after the final report was rendered for run '{run_id}'. Run `jujilin render --stage final` before finishing."
        ));
    }

    HookDecision::allow()
}

fn emit_hook_decision(
    decision: &HookDecision,
    protocol: HookProtocol,
    raw_input: &str,
) -> i32 {
    let use_claude = match protocol {
        HookProtocol::Claude => true,
        HookProtocol::Json => false,
        HookProtocol::Auto => {
            raw_input.contains("\"tool_name\"") || raw_input.contains("\"stop_hook_active\"")
        }
    };

    if use_claude {
        if decision.decision == "allow" {
            return 0;
        }
        let msg = decision
            .reason
            .as_deref()
            .unwrap_or("[jujilin] Action blocked by verification gate.");
        eprintln!("{msg}");
        return 2;
    }

    let out = serde_json::to_string(decision)
        .unwrap_or_else(|_| r#"{"decision":"allow"}"#.to_string());
    println!("{out}");
    0
}

pub fn run_pre_edit_hook(protocol: HookProtocol) -> i32 {
    let mut raw = String::new();
    let _ = io::stdin().read_to_string(&mut raw);
    let decision = match serde_json::from_str::<PreToolUseInput>(&raw) {
        Ok(input) => evaluate_pre_edit(&input),
        Err(_) => HookDecision::allow(),
    };
    emit_hook_decision(&decision, protocol, &raw)
}

pub fn run_post_edit_hook(protocol: HookProtocol) -> i32 {
    let mut raw = String::new();
    let _ = io::stdin().read_to_string(&mut raw);
    let decision = match serde_json::from_str::<StopHookInput>(&raw) {
        Ok(input) => evaluate_post_edit(&input),
        Err(_) => HookDecision::allow(),
    };
    emit_hook_decision(&decision, protocol, &raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_safe_and_mutating_shell_commands() {
        assert_eq!(classify_shell_command("jujilin scan 2>&1"), ShellSafety::Safe);
        assert_eq!(classify_shell_command("git status && git diff --stat"), ShellSafety::Safe);
        assert_eq!(classify_shell_command("rg discount_rate src/ 2>/dev/null"), ShellSafety::Safe);
        assert_eq!(classify_shell_command("rg discount_rate src/ 2>NUL"), ShellSafety::Safe);
        assert_eq!(
            classify_shell_command("cat > .jujilin/runs/t1/dossier.json"),
            ShellSafety::Safe
        );
        assert!(matches!(
            classify_shell_command("sed -i 's/a/b/' src/app.rs"),
            ShellSafety::Mutating(_)
        ));
        assert!(matches!(
            classify_shell_command("echo foo > src/app.rs"),
            ShellSafety::Mutating(_)
        ));
        assert!(matches!(
            classify_shell_command("rm -f src/old.rs"),
            ShellSafety::Mutating(_)
        ));
        assert!(matches!(
            classify_shell_command("git checkout -- src/app.rs"),
            ShellSafety::Mutating(_)
        ));
        assert!(matches!(
            classify_shell_command(r#"Set-Content src/app.rs "x""#),
            ShellSafety::Mutating(_)
        ));
        assert!(matches!(
            classify_shell_command("Remove-Item src/app.rs"),
            ShellSafety::Mutating(_)
        ));
    }

    #[test]
    fn rejects_parent_traversal_from_jujilin_internal_allowlist() {
        assert!(is_jujilin_internal_path(".jujilin/runs/t1/dossier.json"));
        assert!(is_jujilin_internal_path("/repo/.jujilin/active_run"));
        assert!(!is_jujilin_internal_path(".jujilin/../src/app.rs"));
        assert!(!is_jujilin_internal_path("/repo/.jujilin/../../etc/passwd"));
    }

    #[test]
    fn supports_claude_code_native_hook_payloads() {
        let edit_internal: PreToolUseInput = serde_json::from_str(
            r#"{"tool_name":"Edit","tool_input":{"file_path":".jujilin/runs/t1/dossier.json"}}"#,
        )
        .unwrap();
        assert_eq!(evaluate_pre_edit(&edit_internal), HookDecision::allow());

        let bash_mut: PreToolUseInput = serde_json::from_str(
            r#"{"tool_name":"Bash","tool_input":{"command":"sed -i 's/a/b/' src/app.rs"}}"#,
        )
        .unwrap();
        assert!(matches!(
            classify_shell_command(
                extract_shell_command(bash_mut.effective_tool_call().unwrap().1)
                    .unwrap()
                    .as_str()
            ),
            ShellSafety::Mutating(_)
        ));

        let stop_active: StopHookInput =
            serde_json::from_str(r#"{"stop_hook_active":true}"#).unwrap();
        assert!(stop_active.continuation_active);
        assert_eq!(evaluate_post_edit(&stop_active), HookDecision::allow());
    }
}
