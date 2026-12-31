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

    /// Lifecycle hook gate handlers (stdin/stdout JSON protocol; always exits 0)
    Gate {
        #[command(subcommand)]
        hook: GateCommand,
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

        /// Project root directory (defaults to current directory)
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
    PreEdit,
    /// Stop gate prompting continuation if tracked changes lack a final verified HTML report
    PostEdit,
}
