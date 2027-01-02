use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "jujilin",
    version,
    about = "Stack-agnostic verification and change-control harness for large codebases and multi-repo systems"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Stage {
    #[value(name = "pre-edit")]
    PreEdit,
    #[value(name = "final")]
    Final,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::PreEdit => "pre-edit",
            Stage::Final => "final",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AdapterKind {
    Antigravity,
    Claude,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookProtocol {
    Auto,
    Json,
    Claude,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Scaffold jujilin.yaml, hook configs, verification skill, and AGENTS.md
    Setup {
        /// Target project directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,

        /// Agent adapter configuration(s) to generate
        #[arg(long, value_enum, default_value_t = AdapterKind::Antigravity)]
        adapter: AdapterKind,

        /// Keep jujilin files purely local via .git/info/exclude (never touches .gitignore or commits)
        #[arg(long)]
        local_only: bool,

        /// Overwrite existing files (including AGENTS.md)
        #[arg(long)]
        force: bool,
    },

    /// Initialize a new verification run and merge static + ad-hoc external repos
    Init {
        /// Unique task / run identifier (e.g. "inv-142" or "auth-timeout-fix")
        #[arg(long)]
        task: String,

        /// Short human-readable title for the task
        #[arg(long)]
        title: String,

        /// Module name(s) defined in jujilin.yaml whose rules and external projects apply
        #[arg(long = "module")]
        modules: Vec<String>,

        /// Symbol, table, endpoint, event, or pattern to track in blast-radius scans
        #[arg(long = "symbol")]
        symbols: Vec<String>,

        /// External project repo to include (format: "name=/path/to/repo" or "/path/to/repo")
        #[arg(long = "external-repo")]
        external_repos: Vec<String>,

        /// Preferred report/brief language (auto, en, es, pt, fr, de)
        #[arg(long)]
        lang: Option<String>,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Dynamically adjust an active run's scope (invalidates prior approval hash)
    Scope {
        #[command(subcommand)]
        action: ScopeAction,
    },

    /// List all runs recorded in .jujilin/runs/
    Runs {
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Switch the active run
    Use {
        /// Task / run ID to activate
        task: String,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Scan primary and all registered external repos for blast-radius & structural findings
    Scan {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Extra symbols/patterns to scan in addition to scope symbols
        #[arg(long = "symbol")]
        symbols: Vec<String>,

        /// Max matches recorded per file
        #[arg(long, default_value_t = 20)]
        max_per_file: usize,

        /// Max total matches recorded across all repos
        #[arg(long, default_value_t = 500)]
        max_total: usize,

        /// Treat symbol arguments as regular expressions instead of literal strings
        #[arg(long)]
        regex: bool,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Generate bounded Markdown investigation briefs for isolated per-repo subagents
    Brief {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Single repo name ("primary" or external project name)
        #[arg(long)]
        repo: Option<String>,

        /// Generate one brief file per repo under .jujilin/runs/<id>/briefs/
        #[arg(long)]
        all: bool,

        /// Output file path when generating a single brief (prints to stdout if omitted)
        #[arg(long)]
        out: Option<PathBuf>,

        /// Language override (auto, en, es, pt, fr, de)
        #[arg(long)]
        lang: Option<String>,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Capture and diff golden-master characterization snapshots (before / after / diff)
    Snapshot {
        #[command(subcommand)]
        action: SnapshotAction,
    },

    /// Run verification commands, bind results to current diff SHA, and sync dossier.json
    Verify {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Command(s) to execute (supports "repo-name::command" for external repos)
        #[arg(long = "cmd")]
        commands: Vec<String>,

        /// Run only verify_commands from modules touched by the current diff (falls back to verification.commands)
        #[arg(long)]
        smart: bool,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Validate dossier completeness for the specified stage
    Validate {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Validation stage
        #[arg(long, value_enum, default_value_t = Stage::PreEdit)]
        stage: Stage,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Compile a self-contained offline HTML verification book
    Render {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Report stage
        #[arg(long, value_enum, default_value_t = Stage::PreEdit)]
        stage: Stage,

        /// Optional logo image path override (PNG, JPEG, WebP, GIF, SVG)
        #[arg(long)]
        logo: Option<PathBuf>,

        /// Optional favicon path override (ICO, PNG, SVG, etc.)
        #[arg(long)]
        favicon: Option<PathBuf>,

        /// Custom output HTML path
        #[arg(long)]
        out: Option<PathBuf>,

        /// Language override (auto, en, es, pt, fr, de)
        #[arg(long)]
        lang: Option<String>,

        /// Default color theme (auto, dark, light)
        #[arg(long)]
        theme: Option<String>,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Record human approval bound to the canonical hash of scope.json + dossier.json
    Approve {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Expected dossier SHA-256 hash (full or prefix >= 8 chars)
        #[arg(long)]
        sha: Option<String>,

        /// Name of approver
        #[arg(long)]
        by: Option<String>,

        /// Optional approval note
        #[arg(long)]
        note: Option<String>,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Show active run status, hash, validation, approval, and rendered reports
    Status {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Diagnose workspace config, git, branding, external repo paths, and hooks
    Doctor {
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Print the machine-readable dossier.json contract/template for agents
    Schema,

    /// Read-only live database introspection (stored procedures, triggers, views, FKs, constraints)
    Db {
        #[command(subcommand)]
        action: DbAction,
    },

    /// Build a branded multi-run HTML archive portal at .jujilin/index.html
    Portal {
        /// Output HTML path (defaults to .jujilin/index.html)
        #[arg(long)]
        out: Option<PathBuf>,

        /// Optional logo override
        #[arg(long)]
        logo: Option<PathBuf>,

        /// Optional favicon override
        #[arg(long)]
        favicon: Option<PathBuf>,

        /// Language override (auto, en, es, pt, fr, de)
        #[arg(long)]
        lang: Option<String>,

        /// Default color theme (auto, dark, light)
        #[arg(long)]
        theme: Option<String>,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Open a rendered HTML book or the multi-run archive portal in the default browser
    Open {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Stage report to open
        #[arg(long, value_enum, default_value_t = Stage::PreEdit)]
        stage: Stage,

        /// Open the multi-run archive portal (.jujilin/index.html)
        #[arg(long)]
        portal: bool,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Atomically update structured sections inside dossier.json (safe for agents & subagents)
    Record {
        #[command(subcommand)]
        action: RecordAction,
    },

    /// Run CI/PR verification gate and emit a Markdown PR summary comment
    Ci {
        #[command(subcommand)]
        action: CiAction,
    },

    /// Manage .gitignore and local-only .git/info/exclude rules from jujilin.yaml
    Git {
        #[command(subcommand)]
        action: GitAction,
    },

    /// Unbiased handoff and blind adversarial audit of another agent's work
    Audit {
        #[command(subcommand)]
        action: AuditAction,
    },

    /// Export a continuation handoff pack or blind anti-bias audit brief
    Handoff {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,
        /// Strip prior agent claims and emit a blind audit brief instead
        #[arg(long)]
        blind: bool,
        /// Output file path (prints to stdout if omitted)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Language override (auto, en, es, pt, fr, de)
        #[arg(long)]
        lang: Option<String>,
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Inspect or clear local incremental scan and DB introspection caches
    Cache {
        #[command(subcommand)]
        action: CacheAction,
    },

    /// Install this binary to your user bin directory and (on Windows) add it to User PATH
    SelfInstall {
        /// Custom installation directory
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Launch the live interactive TUI control panel (with Vim mode)
    Tui {
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// TUI color palette preset (default, catppuccin, catppuccin-latte, tokyo-night, nord, dracula, gruvbox, rose-pine, kanagawa, solarized, one-dark)
        #[arg(long)]
        palette: Option<String>,
    },

    /// Upgrade workspace hooks/skills/config non-destructively and/or update the jujilin binary
    Update {
        /// Only update workspace hooks, skill, and missing jujilin.yaml sections
        #[arg(long)]
        workspace_only: bool,
        /// Only update the jujilin CLI binary from GitHub Releases
        #[arg(long)]
        binary_only: bool,
        /// Check for workspace drift and newer GitHub releases without modifying anything
        #[arg(long)]
        check: bool,
        /// Also overwrite AGENTS.md / CLAUDE.md when upgrading workspace
        #[arg(long)]
        force_docs: bool,
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Manage isolated Git worktrees for verification runs
    Worktree {
        #[command(subcommand)]
        action: WorktreeAction,
    },

    /// Start a local stdio MCP Context Oracle server for AI coding agents
    Mcp {
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Index, search, and prune institutional tribal-knowledge memory from approved runs
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },

    /// Manage shadow-git flight-recorder checkpoints (without touching HEAD or branches)
    Checkpoint {
        #[command(subcommand)]
        action: CheckpointAction,
    },

    /// Rewind working-tree files to a prior shadow-git checkpoint (saves a safety snapshot first)
    Rewind {
        /// Checkpoint step number to restore
        step: usize,
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Lifecycle hook gate handlers
    Gate {
        #[command(subcommand)]
        hook: GateCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum WorktreeAction {
    /// Create an isolated Git worktree under .jujilin/worktrees/<task>
    Create {
        #[arg(long)]
        task: String,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// List active Git worktrees
    List {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Remove an isolated task worktree
    Clean {
        #[arg(long)]
        task: String,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum CacheAction {
    /// Show cache directory size and entry counts
    Status {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Remove .jujilin/cache/
    Clear {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum GitAction {
    /// Sync .gitignore and/or .git/info/exclude managed blocks from jujilin.yaml
    Sync {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Show effective git policy and warn if any local_only files are already tracked
    Status {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum AuditAction {
    /// Initialize a blind audit run directly from an existing working-tree/branch diff
    Init {
        #[arg(long)]
        task: String,
        #[arg(long)]
        title: String,
        #[arg(long = "symbol")]
        symbols: Vec<String>,
        #[arg(long = "external-repo")]
        external_repos: Vec<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Generate an anti-bias blind audit brief containing only ground truth
    Brief {
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        lang: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Record an independent audit verdict bound to the current git diff SHA
    Record {
        /// PASS | CONCERNS | REJECT
        #[arg(long)]
        verdict: String,
        #[arg(long)]
        summary: String,
        #[arg(long, default_value = "independent-reviewer")]
        reviewer: String,
        /// blind | handoff
        #[arg(long, default_value = "blind")]
        mode: String,
        /// Finding spec: "SEV|CAT|LOCATION|DESCRIPTION[|RECOMMENDATION]"
        #[arg(long = "finding")]
        findings: Vec<String>,
        #[arg(long = "missed-repo")]
        missed_repos: Vec<String>,
        #[arg(long = "missed-edge")]
        missed_edges: Vec<String>,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum RecordAction {
    /// Update problem summary, description, acceptance criteria, or risk level
    Problem {
        #[arg(long)]
        summary: Option<String>,
        #[arg(long)]
        description: Option<String>,
        #[arg(long = "ac")]
        acceptance_criteria: Vec<String>,
        #[arg(long)]
        risk: Option<String>,
        #[arg(long)]
        lang: Option<String>,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Append (or replace starter placeholder) workflow step
    Step {
        #[arg(long)]
        layer: String,
        #[arg(long)]
        component: String,
        #[arg(long)]
        location: String,
        #[arg(long, default_value = "")]
        inputs: String,
        #[arg(long, default_value = "")]
        defaults: String,
        #[arg(long, default_value = "")]
        outputs: String,
        #[arg(long)]
        order: Option<usize>,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Update diagnostic root cause, proof, and optionally append an evidence excerpt
    Diagnostic {
        #[arg(long)]
        root_cause: Option<String>,
        #[arg(long)]
        proof: Option<String>,
        #[arg(long)]
        evidence_title: Option<String>,
        #[arg(long, default_value = "trace")]
        evidence_kind: String,
        #[arg(long, default_value = "")]
        evidence_location: String,
        #[arg(long, default_value = "")]
        evidence_content: String,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Upsert an external project impact assessment (by project name)
    Impact {
        #[arg(long)]
        project: String,
        #[arg(long, default_value = "")]
        coupling: String,
        #[arg(long, default_value = "LOW")]
        risk: String,
        #[arg(long)]
        analysis: String,
        #[arg(long = "ref")]
        references: Vec<String>,
        #[arg(long, default_value = "None")]
        action: String,
        #[arg(long, default_value_t = true)]
        checked: bool,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Upsert an edge case / business invariant (by id)
    EdgeCase {
        #[arg(long)]
        id: String,
        #[arg(long, default_value = "defaults")]
        category: String,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "MEDIUM")]
        severity: String,
        #[arg(long)]
        scenario: String,
        #[arg(long, default_value = "")]
        context: String,
        #[arg(long, default_value = "")]
        example: String,
        #[arg(long, default_value = "")]
        expected: String,
        #[arg(long = "ref")]
        references: Vec<String>,
        #[arg(long)]
        mitigation: String,
        #[arg(long, default_value = "needs_human_check")]
        status: String,
        #[arg(long, default_value = "")]
        resolution: String,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Update proposed fix strategy, planned files, rollback plan, or stage
    Fix {
        #[arg(long)]
        strategy: Option<String>,
        #[arg(long = "file")]
        files: Vec<String>,
        #[arg(long)]
        rollback: Option<String>,
        #[arg(long)]
        stage: Option<String>,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum CiAction {
    /// Validate final dossier, verification status, HTML report, and optional approval for CI/PRs
    Check {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,
        /// Base git ref to diff against (e.g. origin/main)
        #[arg(long)]
        base: Option<String>,
        /// Fail if approval.json is missing or stale
        #[arg(long)]
        require_approval: bool,
        /// Fail if audit.json is missing, stale, or verdict != PASS
        #[arg(long)]
        require_audit: bool,
        /// Optional path to write Markdown PR summary comment
        #[arg(long)]
        pr_comment: Option<PathBuf>,
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum DbAction {
    /// Inspect configured and/or ad-hoc database(s) for triggers, stored procs, views, FKs, and constraints
    Inspect {
        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Ad-hoc DB engine (sqlite, postgres, mysql, mssql, oracle)
        #[arg(long)]
        engine: Option<String>,

        /// Ad-hoc DSN or SQLite file path (never stored in reports)
        #[arg(long)]
        dsn: Option<String>,

        /// Environment variable holding ad-hoc DSN
        #[arg(long)]
        dsn_env: Option<String>,

        /// Logical name for the ad-hoc database
        #[arg(long)]
        name: Option<String>,

        /// Optional schema filter(s)
        #[arg(long = "schema")]
        schemas: Vec<String>,

        /// Include all objects even if they don't match tracked symbols
        #[arg(long)]
        all_objects: bool,

        /// Cache TTL in seconds for live DB introspection (0 disables caching)
        #[arg(long, default_value_t = 3600)]
        ttl: u64,

        /// Bypass DB cache and re-query the database
        #[arg(long)]
        refresh: bool,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Show configured database access permissions and table policies
    Permissions {
        /// Filter to a single database name
        #[arg(long)]
        db: Option<String>,
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Execute a permission-checked read-only SQL query against a configured database
    Query {
        /// Configured database name in jujilin.yaml
        #[arg(long)]
        db: String,
        /// SQL query to execute
        #[arg(long)]
        sql: String,
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Execute a candidate SQL statement inside BEGIN...ROLLBACK and capture before/after row diffs
    DryRun {
        /// Configured database name in jujilin.yaml
        #[arg(long)]
        db: String,
        /// Candidate SQL statement to dry-run
        #[arg(long)]
        sql: String,
        /// Table(s) to snapshot before and after (include trigger-updated / FK tables)
        #[arg(long = "watch-table")]
        watch_tables: Vec<String>,
        /// Run ID to attach db-dry-run.json to (defaults to active run)
        #[arg(long)]
        run: Option<String>,
        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum MemoryAction {
    /// Index all approved runs into .jujilin/memory.json
    Sync {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Search tribal-knowledge memory by symbols, files, or modules
    Query {
        #[arg(long = "symbol")]
        symbols: Vec<String>,
        #[arg(long = "file")]
        files: Vec<String>,
        #[arg(long = "module")]
        modules: Vec<String>,
        #[arg(long, default_value_t = 5)]
        limit: usize,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Remove one run (or all entries) from .jujilin/memory.json
    Prune {
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum CheckpointAction {
    /// Snapshot the current working tree into an isolated shadow git ref
    Save {
        /// Short label describing this checkpoint
        #[arg(long, default_value = "manual")]
        label: String,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// List recorded shadow checkpoints for the active/specified run
    List {
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ScopeAction {
    /// Add an intervening external project to an existing run
    AddRepo {
        /// External repo spec: "name=/path/to/repo" or "/path/to/repo"
        spec: String,

        /// Optional role description
        #[arg(long)]
        role: Option<String>,

        /// Coupling tag(s) (e.g. "db:orders", "event:order.updated")
        #[arg(long = "coupling")]
        couplings: Vec<String>,

        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Add a symbol/table/endpoint pattern to track in an existing run
    AddSymbol {
        /// Symbol or pattern string
        symbol: String,

        /// Run ID (defaults to active run)
        #[arg(long)]
        run: Option<String>,

        /// Project root directory (defaults to current directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum SnapshotAction {
    /// Capture baseline output before making changes
    Before {
        #[arg(long)]
        name: String,
        #[arg(long)]
        cmd: String,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Capture post-change output and automatically diff against baseline
    After {
        #[arg(long)]
        name: String,
        #[arg(long)]
        cmd: String,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Display saved diff between before and after snapshots
    Diff {
        #[arg(long)]
        name: String,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum GateCommand {
    /// PreToolUse gate blocking source edits until pre-edit dossier is validated, rendered, and approved
    PreEdit {
        /// Output protocol: auto-detect, json (Antigravity), or claude (exit 2 + stderr on block)
        #[arg(long, value_enum, default_value_t = HookProtocol::Auto)]
        protocol: HookProtocol,
    },
    /// Stop gate prompting continuation if tracked changes lack a final verified HTML report
    PostEdit {
        /// Output protocol: auto-detect, json (Antigravity), or claude (exit 2 + stderr on block)
        #[arg(long, value_enum, default_value_t = HookProtocol::Auto)]
        protocol: HookProtocol,
    },
}
