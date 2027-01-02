use std::fs;
use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Clear, List, ListItem, ListState, Paragraph, Tabs, Wrap,
};
use ratatui::{Frame, Terminal};

use crate::audit::{self, AuditReport};
use crate::branding;
use crate::cli::Stage;
use crate::config::{CONFIG_FILENAME, JujilinConfig, ResolvedGuideline};
use crate::db::LiveDbReport;
use crate::diff::{self, DiffBundle, LineKind};
use crate::i18n;
use crate::portal;
use crate::renderer;
use crate::risk::{self, DiffRiskReport};
use crate::scanner::{self, BlastRadiusReport};
use crate::schema;
use crate::state::{
    self, Approval, Dossier, RenderMeta, Scope, compute_run_hash,
};
use crate::updater::{self, WorkspaceSyncStatus};
use crate::verify::{self, SnapshotDiff, VerificationRecord};
use crate::worktree::{self, WorktreeEntry};

const AUTO_REFRESH_INTERVAL: Duration = Duration::from_millis(1500);
const POLL_INTERVAL: Duration = Duration::from_millis(250);

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode().context("Failed to enable terminal raw mode")?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen).context("Failed to enter alternate screen")?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend).context("Failed to initialize ratatui terminal")?;
        Ok(Self { terminal })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Runs,
    Detail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    Overview = 0,
    Workflow = 1,
    Impacts = 2,
    EdgeCases = 3,
    DiffVerify = 4,
    Audit = 5,
    Worktrees = 6,
}

impl DetailTab {
    pub const ALL: [DetailTab; 7] = [
        DetailTab::Overview,
        DetailTab::Workflow,
        DetailTab::Impacts,
        DetailTab::EdgeCases,
        DetailTab::DiffVerify,
        DetailTab::Audit,
        DetailTab::Worktrees,
    ];

    pub fn title(self) -> &'static str {
        match self {
            DetailTab::Overview => "1:Overview",
            DetailTab::Workflow => "2:Workflow",
            DetailTab::Impacts => "3:Impacts/DB",
            DetailTab::EdgeCases => "4:Edge Cases",
            DetailTab::DiffVerify => "5:Diff/Verify",
            DetailTab::Audit => "6:Audit",
            DetailTab::Worktrees => "7:Worktrees",
        }
    }

    pub fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::ALL.len()]
    }

    pub fn next(self) -> Self {
        Self::from_index((self as usize) + 1)
    }

    pub fn prev(self) -> Self {
        Self::from_index(((self as usize) + Self::ALL.len() - 1) % Self::ALL.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    Search,
    Command,
    Help,
    ConfirmApprove,
    ConfirmUpdate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalState {
    Approved,
    Stale,
    Pending,
}

#[derive(Debug, Clone)]
pub struct RunSnapshot {
    pub task_id: String,
    pub scope: Scope,
    pub dossier: Dossier,
    pub hash: String,
    pub pre_errors: Vec<String>,
    pub final_errors: Vec<String>,
    pub approval: Option<Approval>,
    pub approval_state: ApprovalState,
    pub render_meta: Option<RenderMeta>,
    pub blast: Option<BlastRadiusReport>,
    pub live_db: Option<LiveDbReport>,
    pub verification: Option<VerificationRecord>,
    pub snapshots: Vec<SnapshotDiff>,
    pub audit: Option<AuditReport>,
    pub diffs: DiffBundle,
    pub risk_report: Option<DiffRiskReport>,
    pub guidelines: Vec<ResolvedGuideline>,
}

impl RunSnapshot {
    pub fn gate_badge(&self) -> (&'static str, Color) {
        if self.verification.as_ref().is_some_and(|v| v.all_passed)
            && self.final_errors.is_empty()
        {
            ("VERIFIED", Color::Green)
        } else if self.approval_state == ApprovalState::Approved {
            ("APPROVED", Color::Cyan)
        } else if self.pre_errors.is_empty() {
            ("READY", Color::Yellow)
        } else {
            ("BLOCKED", Color::Red)
        }
    }

    pub fn approval_icon(&self) -> &'static str {
        match self.approval_state {
            ApprovalState::Approved => "✓",
            ApprovalState::Stale => "~",
            ApprovalState::Pending => "•",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TuiPalette {
    pub id: &'static str,
    pub label: &'static str,
    pub bg: Color,
    pub surface: Color,
    pub fg: Color,
    pub muted: Color,
    pub primary: Color,
    pub accent: Color,
    pub ok: Color,
    pub warn: Color,
    pub bad: Color,
    pub on_pill: Color,
}

pub const TUI_PALETTES: &[TuiPalette] = &[
    TuiPalette {
        id: "default",
        label: "Default",
        bg: Color::Reset,
        surface: Color::DarkGray,
        fg: Color::Reset,
        muted: Color::DarkGray,
        primary: Color::Cyan,
        accent: Color::Magenta,
        ok: Color::Green,
        warn: Color::Yellow,
        bad: Color::Red,
        on_pill: Color::Black,
    },
    TuiPalette {
        id: "catppuccin",
        label: "Catppuccin Mocha",
        bg: Color::Rgb(0x1e, 0x1e, 0x2e),
        surface: Color::Rgb(0x31, 0x32, 0x44),
        fg: Color::Rgb(0xcd, 0xd6, 0xf4),
        muted: Color::Rgb(0x6c, 0x70, 0x86),
        primary: Color::Rgb(0xcb, 0xa6, 0xf7),
        accent: Color::Rgb(0xf5, 0xc2, 0xe7),
        ok: Color::Rgb(0xa6, 0xe3, 0xa1),
        warn: Color::Rgb(0xf9, 0xe2, 0xaf),
        bad: Color::Rgb(0xf3, 0x8b, 0xa8),
        on_pill: Color::Rgb(0x11, 0x11, 0x1b),
    },
    TuiPalette {
        id: "catppuccin-latte",
        label: "Catppuccin Latte",
        bg: Color::Rgb(0xef, 0xf1, 0xf5),
        surface: Color::Rgb(0xcc, 0xd0, 0xda),
        fg: Color::Rgb(0x4c, 0x4f, 0x69),
        muted: Color::Rgb(0x6c, 0x6f, 0x85),
        primary: Color::Rgb(0x88, 0x39, 0xef),
        accent: Color::Rgb(0x1e, 0x66, 0xf5),
        ok: Color::Rgb(0x40, 0xa0, 0x2b),
        warn: Color::Rgb(0xdf, 0x8e, 0x1d),
        bad: Color::Rgb(0xd2, 0x0f, 0x39),
        on_pill: Color::Rgb(0xef, 0xf1, 0xf5),
    },
    TuiPalette {
        id: "tokyo-night",
        label: "Tokyo Night",
        bg: Color::Rgb(0x1a, 0x1b, 0x26),
        surface: Color::Rgb(0x29, 0x2e, 0x42),
        fg: Color::Rgb(0xc0, 0xca, 0xf5),
        muted: Color::Rgb(0x56, 0x5f, 0x89),
        primary: Color::Rgb(0x7a, 0xa2, 0xf7),
        accent: Color::Rgb(0xbb, 0x9a, 0xf7),
        ok: Color::Rgb(0x9e, 0xce, 0x6a),
        warn: Color::Rgb(0xe0, 0xaf, 0x68),
        bad: Color::Rgb(0xf7, 0x76, 0x8e),
        on_pill: Color::Rgb(0x16, 0x16, 0x1e),
    },
    TuiPalette {
        id: "nord",
        label: "Nord",
        bg: Color::Rgb(0x2e, 0x34, 0x40),
        surface: Color::Rgb(0x43, 0x4c, 0x5e),
        fg: Color::Rgb(0xec, 0xef, 0xf4),
        muted: Color::Rgb(0x61, 0x6e, 0x88),
        primary: Color::Rgb(0x88, 0xc0, 0xd0),
        accent: Color::Rgb(0xb4, 0x8e, 0xad),
        ok: Color::Rgb(0xa3, 0xbe, 0x8c),
        warn: Color::Rgb(0xeb, 0xcb, 0x8b),
        bad: Color::Rgb(0xbf, 0x61, 0x6a),
        on_pill: Color::Rgb(0x2e, 0x34, 0x40),
    },
    TuiPalette {
        id: "dracula",
        label: "Dracula",
        bg: Color::Rgb(0x28, 0x2a, 0x36),
        surface: Color::Rgb(0x44, 0x47, 0x5a),
        fg: Color::Rgb(0xf8, 0xf8, 0xf2),
        muted: Color::Rgb(0x62, 0x72, 0xa4),
        primary: Color::Rgb(0xbd, 0x93, 0xf9),
        accent: Color::Rgb(0xff, 0x79, 0xc6),
        ok: Color::Rgb(0x50, 0xfa, 0x7b),
        warn: Color::Rgb(0xf1, 0xfa, 0x8c),
        bad: Color::Rgb(0xff, 0x55, 0x55),
        on_pill: Color::Rgb(0x21, 0x22, 0x2c),
    },
    TuiPalette {
        id: "gruvbox",
        label: "Gruvbox",
        bg: Color::Rgb(0x28, 0x28, 0x28),
        surface: Color::Rgb(0x3c, 0x38, 0x36),
        fg: Color::Rgb(0xeb, 0xdb, 0xb2),
        muted: Color::Rgb(0x92, 0x83, 0x74),
        primary: Color::Rgb(0xfa, 0xbd, 0x2f),
        accent: Color::Rgb(0xfe, 0x80, 0x19),
        ok: Color::Rgb(0xb8, 0xbb, 0x26),
        warn: Color::Rgb(0xd7, 0x99, 0x21),
        bad: Color::Rgb(0xfb, 0x49, 0x34),
        on_pill: Color::Rgb(0x1d, 0x20, 0x21),
    },
    TuiPalette {
        id: "rose-pine",
        label: "Rosé Pine",
        bg: Color::Rgb(0x19, 0x17, 0x24),
        surface: Color::Rgb(0x26, 0x23, 0x3a),
        fg: Color::Rgb(0xe0, 0xde, 0xf4),
        muted: Color::Rgb(0x6e, 0x6a, 0x86),
        primary: Color::Rgb(0xc4, 0xa7, 0xe7),
        accent: Color::Rgb(0xeb, 0xbc, 0xba),
        ok: Color::Rgb(0x9c, 0xcf, 0xd8),
        warn: Color::Rgb(0xf6, 0xc1, 0x77),
        bad: Color::Rgb(0xeb, 0x6f, 0x92),
        on_pill: Color::Rgb(0x19, 0x17, 0x24),
    },
    TuiPalette {
        id: "kanagawa",
        label: "Kanagawa",
        bg: Color::Rgb(0x1f, 0x1f, 0x28),
        surface: Color::Rgb(0x2a, 0x2a, 0x37),
        fg: Color::Rgb(0xdc, 0xd7, 0xba),
        muted: Color::Rgb(0x72, 0x71, 0x69),
        primary: Color::Rgb(0x7e, 0x9c, 0xd8),
        accent: Color::Rgb(0x95, 0x7f, 0xb8),
        ok: Color::Rgb(0x98, 0xbb, 0x6c),
        warn: Color::Rgb(0xe6, 0xc3, 0x84),
        bad: Color::Rgb(0xe4, 0x68, 0x76),
        on_pill: Color::Rgb(0x16, 0x16, 0x1d),
    },
    TuiPalette {
        id: "solarized",
        label: "Solarized Dark",
        bg: Color::Rgb(0x00, 0x2b, 0x36),
        surface: Color::Rgb(0x07, 0x36, 0x42),
        fg: Color::Rgb(0xee, 0xe8, 0xd5),
        muted: Color::Rgb(0x58, 0x6e, 0x75),
        primary: Color::Rgb(0x26, 0x8b, 0xd2),
        accent: Color::Rgb(0xd3, 0x36, 0x82),
        ok: Color::Rgb(0x85, 0x99, 0x00),
        warn: Color::Rgb(0xb5, 0x89, 0x00),
        bad: Color::Rgb(0xdc, 0x32, 0x2f),
        on_pill: Color::Rgb(0x00, 0x2b, 0x36),
    },
    TuiPalette {
        id: "one-dark",
        label: "One Dark",
        bg: Color::Rgb(0x28, 0x2c, 0x34),
        surface: Color::Rgb(0x3e, 0x44, 0x51),
        fg: Color::Rgb(0xab, 0xb2, 0xbf),
        muted: Color::Rgb(0x5c, 0x63, 0x70),
        primary: Color::Rgb(0x61, 0xaf, 0xef),
        accent: Color::Rgb(0xc6, 0x78, 0xdd),
        ok: Color::Rgb(0x98, 0xc3, 0x79),
        warn: Color::Rgb(0xe5, 0xc0, 0x7b),
        bad: Color::Rgb(0xe0, 0x6c, 0x75),
        on_pill: Color::Rgb(0x21, 0x25, 0x2b),
    },
];

pub fn find_tui_palette(raw: &str) -> Option<&'static TuiPalette> {
    let norm = raw.trim().to_ascii_lowercase().replace(['_', ' '], "-");
    let canonical = match norm.as_str() {
        "default" | "ansi" => "default",
        "catppuccin" | "catpuccin" | "catppuccin-mocha" | "catpuccin-mocha" | "mocha" => {
            "catppuccin"
        }
        "catppuccin-latte" | "catpuccin-latte" | "latte" => "catppuccin-latte",
        "tokyo-night" | "tokyo" | "tokyonight" => "tokyo-night",
        "nord" => "nord",
        "dracula" => "dracula",
        "gruvbox" | "gruvbox-dark" => "gruvbox",
        "rose-pine" | "rosepine" | "rose-pine-moon" => "rose-pine",
        "kanagawa" | "kanagawa-wave" => "kanagawa",
        "solarized" | "solarized-dark" => "solarized",
        "one-dark" | "onedark" => "one-dark",
        _ => return None,
    };
    TUI_PALETTES.iter().find(|p| p.id == canonical)
}

pub fn valid_tui_palette_names() -> String {
    TUI_PALETTES
        .iter()
        .map(|p| p.id)
        .collect::<Vec<_>>()
        .join(", ")
}

fn tui_palette_pref_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("JUJILIN_TUI_PALETTE_FILE")
        && !explicit.trim().is_empty()
    {
        return Some(PathBuf::from(explicit));
    }
    if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA")
            .map(|d| PathBuf::from(d).join("jujilin").join("tui-palette"))
    } else {
        std::env::var_os("HOME").map(|d| PathBuf::from(d).join(".jujilin").join("tui-palette"))
    }
}

fn load_saved_tui_palette() -> Option<&'static TuiPalette> {
    let path = tui_palette_pref_path()?;
    let raw = fs::read_to_string(path).ok()?;
    find_tui_palette(&raw)
}

fn save_tui_palette_pref(id: &str) {
    if let Some(path) = tui_palette_pref_path() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, format!("{id}\n"));
    }
}

pub struct AppState {
    pub root: PathBuf,
    repo_root: PathBuf,
    worktrees: Vec<WorktreeEntry>,
    selected_worktree: usize,
    config: JujilinConfig,
    palette: &'static TuiPalette,
    active_run: Option<String>,
    runs: Vec<RunSnapshot>,
    filtered_indices: Vec<usize>,
    focus: Pane,
    tab: DetailTab,
    mode: InputMode,
    selected_run: usize,
    detail_scroll: u16,
    pending_g: bool,
    search_query: String,
    cmd_input: String,
    status_msg: String,
    workspace_status: WorkspaceSyncStatus,
    available_release: Option<updater::ReleaseCheck>,
    should_quit: bool,
}

impl AppState {
    pub fn new(root: &Path) -> Result<Self> {
        let mut app = Self {
            root: root.to_path_buf(),
            repo_root: root.to_path_buf(),
            worktrees: Vec::new(),
            selected_worktree: 0,
            config: JujilinConfig::default(),
            palette: &TUI_PALETTES[0],
            active_run: None,
            runs: Vec::new(),
            filtered_indices: Vec::new(),
            focus: Pane::Runs,
            tab: DetailTab::Overview,
            mode: InputMode::Normal,
            selected_run: 0,
            detail_scroll: 0,
            pending_g: false,
            search_query: String::new(),
            cmd_input: String::new(),
            status_msg: "Ready — press ? for Vim help, P for palette, : for commands, q to quit".to_string(),
            workspace_status: WorkspaceSyncStatus::default(),
            available_release: None,
            should_quit: false,
        };
        app.reload()?;
        if !app.config.tui.palette.trim().is_empty()
            && let Some(p) = find_tui_palette(&app.config.tui.palette)
        {
            app.palette = p;
        } else if let Some(p) = load_saved_tui_palette() {
            app.palette = p;
        }
        Ok(app)
    }

    pub fn palette(&self) -> &'static TuiPalette {
        self.palette
    }

    pub fn set_palette(&mut self, name: &str, persist: bool) -> Result<&'static TuiPalette> {
        let Some(p) = find_tui_palette(name) else {
            anyhow::bail!(
                "Unknown TUI palette '{name}'. Valid palettes: {}",
                valid_tui_palette_names()
            );
        };
        self.palette = p;
        if persist {
            save_tui_palette_pref(p.id);
        }
        self.status_msg = format!("Palette: {} ({})", p.label, p.id);
        Ok(p)
    }

    pub fn cycle_palette(&mut self, persist: bool) {
        let cur = TUI_PALETTES
            .iter()
            .position(|p| p.id == self.palette.id)
            .unwrap_or(0);
        let next = &TUI_PALETTES[(cur + 1) % TUI_PALETTES.len()];
        self.palette = next;
        if persist {
            save_tui_palette_pref(next.id);
        }
        self.status_msg = format!("Palette: {} ({})", next.label, next.id);
    }

    pub fn reload(&mut self) -> Result<()> {
        let prev_task_id = self.selected_run().map(|r| r.task_id.clone());

        self.config = JujilinConfig::load_optional(&self.root)?;
        self.active_run = state::read_active_run(&self.root)?;
        self.workspace_status = updater::check_workspace_status(&self.root);

        let mut wts = worktree::inspect_worktrees(&self.repo_root);
        if wts.is_empty() {
            wts = worktree::inspect_worktrees(&self.root);
        }
        if let Some(main_wt) = wts.iter().find(|w| w.is_main) {
            self.repo_root = main_wt.path.clone();
        }
        let prev_sel_wt_path = self.worktrees.get(self.selected_worktree).map(|w| w.path.clone());
        self.worktrees = wts;
        if let Some(ref p) = prev_sel_wt_path
            && let Some(idx) = self.worktrees.iter().position(|w| worktree::paths_equal(&w.path, p))
        {
            self.selected_worktree = idx;
        } else if let Some(idx) = self
            .worktrees
            .iter()
            .position(|w| worktree::paths_equal(&w.path, &self.root))
        {
            self.selected_worktree = idx;
        } else if self.selected_worktree >= self.worktrees.len() {
            self.selected_worktree = self.worktrees.len().saturating_sub(1);
        }
        if self.available_release.is_none()
            && !updater::update_check_disabled(&self.config.updates)
            && let Some(cache_path) = updater::update_cache_path()
        {
            self.available_release = updater::release_from_cache_path(&cache_path);
        }

        let ids = state::list_runs(&self.root)?;
        let mut snapshots = Vec::with_capacity(ids.len());

        for id in ids {
            let rdir = state::run_dir(&self.root, &id);
            let Ok(Some(scope)) = state::read_optional_json::<Scope>(&rdir.join("scope.json"))
            else {
                continue;
            };
            let dossier = state::read_optional_json::<Dossier>(&rdir.join("dossier.json"))
                .ok()
                .flatten()
                .unwrap_or_else(|| Dossier::starter(&scope));
            let hash = compute_run_hash(&scope, &dossier).unwrap_or_default();
            let pre_errors = schema::validate_dossier(&scope, &dossier, Stage::PreEdit);
            let final_errors = schema::validate_dossier(&scope, &dossier, Stage::Final);
            let approval = state::read_optional_json::<Approval>(&rdir.join("approval.json"))
                .ok()
                .flatten();
            let approval_state = match approval.as_ref() {
                Some(a) if a.dossier_sha256 == hash => ApprovalState::Approved,
                Some(_) => ApprovalState::Stale,
                None => ApprovalState::Pending,
            };
            let render_meta =
                state::read_optional_json::<RenderMeta>(&rdir.join("render-meta.json"))
                    .ok()
                    .flatten();
            let blast = state::read_optional_json::<BlastRadiusReport>(
                &rdir.join("blast-radius.json"),
            )
            .ok()
            .flatten();
            let live_db =
                state::read_optional_json::<LiveDbReport>(&rdir.join("db-objects.json"))
                    .ok()
                    .flatten();
            let verification =
                state::read_optional_json::<VerificationRecord>(&rdir.join("verification.json"))
                    .ok()
                    .flatten();
            let run_snaps = verify::load_snapshot_diffs(&self.root, &id);
            let audit = state::read_optional_json::<AuditReport>(&rdir.join("audit.json"))
                .ok()
                .flatten();
            let diffs = diff::collect_diffs(&scope).unwrap_or_default();
            let risk_report = Some(risk::assess_diff_risk(
                &self.root,
                &diffs,
                blast.as_ref(),
                &self.config.budget,
            ));
            let guidelines = self.config.resolve_guidelines(&scope);

            snapshots.push(RunSnapshot {
                task_id: id,
                scope,
                dossier,
                hash,
                pre_errors,
                final_errors,
                approval,
                approval_state,
                render_meta,
                blast,
                live_db,
                verification,
                snapshots: run_snaps,
                audit,
                diffs,
                risk_report,
                guidelines,
            });
        }

        self.runs = snapshots;
        self.apply_filter();

        if let Some(target_id) = prev_task_id.or_else(|| self.active_run.clone())
            && let Some(pos) = self
                .filtered_indices
                .iter()
                .position(|&i| self.runs[i].task_id == target_id)
        {
            self.selected_run = pos;
        } else if self.selected_run >= self.filtered_indices.len() {
            self.selected_run = self.filtered_indices.len().saturating_sub(1);
        }

        Ok(())
    }

    fn apply_filter(&mut self) {
        let q = self.search_query.trim().to_lowercase();
        self.filtered_indices = self
            .runs
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                if q.is_empty() {
                    return true;
                }
                r.task_id.to_lowercase().contains(&q)
                    || r.scope.title.to_lowercase().contains(&q)
                    || r.dossier.risk_level.to_lowercase().contains(&q)
                    || r.dossier.stage.to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect();
        if self.selected_run >= self.filtered_indices.len() {
            self.selected_run = self.filtered_indices.len().saturating_sub(1);
        }
    }

    pub fn should_quit(&self) -> bool {
        self.should_quit
    }

    pub fn mode(&self) -> &InputMode {
        &self.mode
    }

    pub fn tab(&self) -> DetailTab {
        self.tab
    }

    pub fn focus(&self) -> Pane {
        self.focus
    }

    pub fn selected_run(&self) -> Option<&RunSnapshot> {
        self.filtered_indices
            .get(self.selected_run)
            .and_then(|&i| self.runs.get(i))
    }

    pub fn filtered_count(&self) -> usize {
        self.filtered_indices.len()
    }

    pub fn status_msg(&self) -> &str {
        &self.status_msg
    }

    pub fn detail_scroll(&self) -> u16 {
        self.detail_scroll
    }

    pub fn config(&self) -> &JujilinConfig {
        &self.config
    }

    pub fn active_run(&self) -> Option<&str> {
        self.active_run.as_deref()
    }

    pub fn workspace_status(&self) -> &WorkspaceSyncStatus {
        &self.workspace_status
    }

    pub fn available_release(&self) -> Option<&updater::ReleaseCheck> {
        self.available_release.as_ref()
    }

    pub fn worktrees(&self) -> &[WorktreeEntry] {
        &self.worktrees
    }

    pub fn current_root(&self) -> &Path {
        &self.root
    }

    pub fn load_cached_release_from(&mut self, cache_path: &Path) {
        self.available_release = updater::release_from_cache_path(cache_path);
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        // Windows crossterm emits Press + Release events; ignore non-Press to avoid double-firing.
        if key.kind != KeyEventKind::Press {
            return;
        }

        match self.mode.clone() {
            InputMode::Normal => self.handle_normal_key(key),
            InputMode::Search => self.handle_search_key(key),
            InputMode::Command => self.handle_command_key(key),
            InputMode::Help => self.handle_help_key(key),
            InputMode::ConfirmApprove => self.handle_confirm_approve_key(key),
            InputMode::ConfirmUpdate => self.handle_confirm_update_key(key),
        }
    }

    fn handle_normal_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        // Handle pending `g` for `gg`.
        if self.pending_g {
            self.pending_g = false;
            if matches!(key.code, KeyCode::Char('g')) {
                match self.focus {
                    Pane::Runs => {
                        if !self.filtered_indices.is_empty() {
                            self.selected_run = 0;
                            self.detail_scroll = 0;
                        }
                    }
                    Pane::Detail => {
                        if self.tab == DetailTab::Worktrees {
                            self.selected_worktree = 0;
                        } else {
                            self.detail_scroll = 0;
                        }
                    }
                }
                return;
            }
        }

        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('c') if ctrl => self.should_quit = true,

            // Vertical navigation
            KeyCode::Char('j') | KeyCode::Down => self.move_down(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_up(1),
            KeyCode::Char('d') if ctrl => self.move_down(10),
            KeyCode::Char('u') if ctrl => self.move_up(10),
            KeyCode::PageDown => self.move_down(10),
            KeyCode::PageUp => self.move_up(10),
            KeyCode::Char('g') => self.pending_g = true,
            KeyCode::Char('G') => match self.focus {
                Pane::Runs => {
                    if !self.filtered_indices.is_empty() {
                        self.selected_run = self.filtered_indices.len() - 1;
                        self.detail_scroll = 0;
                    }
                }
                Pane::Detail => {
                    if self.tab == DetailTab::Worktrees {
                        if !self.worktrees.is_empty() {
                            self.selected_worktree = self.worktrees.len() - 1;
                        }
                    } else {
                        self.detail_scroll = self.detail_scroll.saturating_add(200);
                    }
                }
            },

            // Horizontal navigation (panes & tabs)
            KeyCode::Char('h') | KeyCode::Left => {
                if self.focus == Pane::Detail {
                    self.tab = self.tab.prev();
                    self.detail_scroll = 0;
                } else {
                    self.focus = Pane::Runs;
                }
            }
            KeyCode::Char('l') | KeyCode::Right => {
                if self.focus == Pane::Runs {
                    self.focus = Pane::Detail;
                } else {
                    self.tab = self.tab.next();
                    self.detail_scroll = 0;
                }
            }
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Pane::Runs => Pane::Detail,
                    Pane::Detail => Pane::Runs,
                };
            }
            KeyCode::BackTab => {
                self.tab = self.tab.prev();
                self.detail_scroll = 0;
            }

            // Direct tab jumps
            KeyCode::Char(c @ '1'..='7') => {
                let idx = (c as u8 - b'1') as usize;
                self.tab = DetailTab::from_index(idx);
                self.focus = Pane::Detail;
                self.detail_scroll = 0;
            }
            KeyCode::Char('w') => {
                self.tab = DetailTab::Worktrees;
                self.focus = Pane::Detail;
                self.detail_scroll = 0;
            }
            KeyCode::Char('[') => self.action_cycle_worktree(-1),
            KeyCode::Char(']') => self.action_cycle_worktree(1),
            KeyCode::Char('t') if self.tab == DetailTab::Worktrees => {
                self.action_open_worktree_terminal(None, false);
            }
            KeyCode::Char('T') if self.tab == DetailTab::Worktrees => {
                self.action_open_worktree_terminal(None, true);
            }

            // Modes & overlays
            KeyCode::Char('/') => {
                self.mode = InputMode::Search;
                self.status_msg = "Filter runs by id, title, stage, or risk".to_string();
            }
            KeyCode::Char(':') => {
                self.mode = InputMode::Command;
                self.cmd_input.clear();
            }
            KeyCode::Char('?') => {
                self.mode = InputMode::Help;
            }

            // Quick actions
            KeyCode::Enter => {
                if self.focus == Pane::Runs {
                    self.action_set_active_run();
                } else if self.tab == DetailTab::Worktrees {
                    if let Some(wt) = self.worktrees.get(self.selected_worktree) {
                        let p = wt.path.clone();
                        self.action_switch_worktree(p);
                    }
                } else {
                    self.action_open_html(None);
                }
            }
            KeyCode::Char('a') => {
                if let Some(run) = self.selected_run() {
                    if !run.pre_errors.is_empty() {
                        self.status_msg = format!(
                            "Cannot approve '{}': {} pre-edit validation error(s)",
                            run.task_id,
                            run.pre_errors.len()
                        );
                    } else {
                        self.mode = InputMode::ConfirmApprove;
                    }
                } else {
                    self.status_msg = "No run selected.".to_string();
                }
            }
            KeyCode::Char('o') => self.action_open_html(None),
            KeyCode::Char('p') => self.action_open_portal(),
            KeyCode::Char('P') => self.cycle_palette(true),
            KeyCode::Char('s') => self.action_scan(),
            KeyCode::Char('v') => self.action_verify(),
            KeyCode::Char('b') => self.action_blind_audit_brief(),
            KeyCode::Char('e') if self.tab == DetailTab::EdgeCases => {
                self.action_cycle_edge_case_status();
            }
            KeyCode::Char('u') => {
                if self.workspace_status.configured {
                    self.mode = InputMode::ConfirmUpdate;
                } else {
                    self.status_msg = "Workspace not configured yet (run `jujilin setup`).".to_string();
                }
            }
            KeyCode::Char('U') => match updater::update_binary_from_github() {
                Ok(msg) => {
                    self.available_release = None;
                    self.status_msg = msg;
                }
                Err(e) => self.status_msg = format!("Binary update failed: {e:#}"),
            },
            KeyCode::Char('r') => match self.reload() {
                Ok(()) => self.status_msg = "Reloaded state from disk.".to_string(),
                Err(e) => self.status_msg = format!("Reload failed: {e:#}"),
            },
            _ => {}
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter => {
                self.mode = InputMode::Normal;
                self.status_msg = if self.search_query.is_empty() {
                    "Filter cleared.".to_string()
                } else {
                    format!(
                        "Filter '{}' ({} match(es))",
                        self.search_query,
                        self.filtered_indices.len()
                    )
                };
            }
            KeyCode::Esc => {
                self.search_query.clear();
                self.apply_filter();
                self.mode = InputMode::Normal;
                self.status_msg = "Filter cleared.".to_string();
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                self.apply_filter();
            }
            KeyCode::Char(c) => {
                self.search_query.push(c);
                self.apply_filter();
            }
            _ => {}
        }
    }

    fn handle_command_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.cmd_input.clear();
                self.mode = InputMode::Normal;
            }
            KeyCode::Backspace => {
                self.cmd_input.pop();
                if self.cmd_input.is_empty() {
                    self.mode = InputMode::Normal;
                }
            }
            KeyCode::Enter => {
                let raw = self.cmd_input.trim().to_string();
                self.cmd_input.clear();
                self.mode = InputMode::Normal;
                if !raw.is_empty() {
                    self.execute_command(&raw);
                }
            }
            KeyCode::Char(c) => {
                self.cmd_input.push(c);
            }
            _ => {}
        }
    }

    fn handle_help_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') | KeyCode::Enter => {
                self.mode = InputMode::Normal;
            }
            _ => {}
        }
    }

    fn handle_confirm_approve_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                self.mode = InputMode::Normal;
                self.action_approve("Approved via jujilin TUI");
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = InputMode::Normal;
                self.status_msg = "Approval cancelled.".to_string();
            }
            _ => {}
        }
    }

    fn handle_confirm_update_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                self.mode = InputMode::Normal;
                self.action_update_hooks();
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = InputMode::Normal;
                self.status_msg = "Workspace update cancelled.".to_string();
            }
            _ => {}
        }
    }

    fn move_down(&mut self, amount: usize) {
        match self.focus {
            Pane::Runs => {
                if !self.filtered_indices.is_empty() {
                    let max = self.filtered_indices.len() - 1;
                    self.selected_run = (self.selected_run + amount).min(max);
                    self.detail_scroll = 0;
                }
            }
            Pane::Detail => {
                if self.tab == DetailTab::Worktrees {
                    if !self.worktrees.is_empty() {
                        let max = self.worktrees.len() - 1;
                        self.selected_worktree = (self.selected_worktree + amount).min(max);
                    }
                } else {
                    self.detail_scroll = self.detail_scroll.saturating_add(amount as u16);
                }
            }
        }
    }

    fn move_up(&mut self, amount: usize) {
        match self.focus {
            Pane::Runs => {
                self.selected_run = self.selected_run.saturating_sub(amount);
                self.detail_scroll = 0;
            }
            Pane::Detail => {
                if self.tab == DetailTab::Worktrees {
                    self.selected_worktree = self.selected_worktree.saturating_sub(amount);
                } else {
                    self.detail_scroll = self.detail_scroll.saturating_sub(amount as u16);
                }
            }
        }
    }

    pub fn execute_command(&mut self, raw: &str) {
        let trimmed = raw.trim().trim_start_matches(':');
        let (cmd, arg) = match trimmed.split_once(char::is_whitespace) {
            Some((c, rest)) => (c, rest.trim()),
            None => (trimmed, ""),
        };

        match cmd {
            "q" | "quit" => self.should_quit = true,
            "h" | "help" => self.mode = InputMode::Help,
            "r" | "refresh" => match self.reload() {
                Ok(()) => self.status_msg = "Reloaded state from disk.".to_string(),
                Err(e) => self.status_msg = format!("Reload failed: {e:#}"),
            },
            "use" => {
                if arg.is_empty() {
                    self.action_set_active_run();
                } else {
                    let rdir = state::run_dir(&self.root, arg);
                    if !rdir.join("scope.json").exists() {
                        self.status_msg = format!("Run '{arg}' does not exist.");
                    } else if let Err(e) = state::write_active_run(&self.root, arg) {
                        self.status_msg = format!("Failed to switch active run: {e:#}");
                    } else {
                        let _ = self.reload();
                        self.status_msg = format!("Active run switched to '{arg}'.");
                    }
                }
            }
            "a" | "approve" => {
                let note = if arg.is_empty() {
                    "Approved via jujilin TUI"
                } else {
                    arg
                };
                self.action_approve(note);
            }
            "render" => {
                let stage = match arg {
                    "final" => Stage::Final,
                    _ => Stage::PreEdit,
                };
                match self.render_stage(stage) {
                    Ok(path) => {
                        let _ = self.reload();
                        self.status_msg = format!(
                            "Rendered {} book: {}",
                            stage.as_str(),
                            path.display()
                        );
                    }
                    Err(e) => self.status_msg = format!("Render failed: {e:#}"),
                }
            }
            "o" | "open" => match arg {
                "portal" => self.action_open_portal(),
                "final" => self.action_open_html(Some(Stage::Final)),
                "pre" | "pre-edit" => self.action_open_html(Some(Stage::PreEdit)),
                _ => self.action_open_html(None),
            },
            "portal" => self.action_open_portal(),
            "scan" => self.action_scan(),
            "verify" => self.action_verify(),
            "audit" => self.action_blind_audit_brief(),
            "wt" | "worktrees" => {
                self.tab = DetailTab::Worktrees;
                self.focus = Pane::Detail;
                self.detail_scroll = 0;
            }
            "wt-create" => {
                let parts: Vec<&str> = arg.split_whitespace().collect();
                let Some(task) = parts.first() else {
                    self.status_msg = "Usage: :wt-create <task> [branch] [base]".to_string();
                    return;
                };
                let branch = parts.get(1).copied();
                let base = parts.get(2).copied();
                match worktree::create_worktree(&self.repo_root, task, branch, base) {
                    Ok(p) => {
                        let _ = self.reload();
                        if let Some(idx) = self
                            .worktrees
                            .iter()
                            .position(|w| worktree::paths_equal(&w.path, &p))
                        {
                            self.selected_worktree = idx;
                        }
                        self.tab = DetailTab::Worktrees;
                        self.focus = Pane::Detail;
                        self.status_msg = format!("Created worktree '{}' at {}", task, p.display());
                    }
                    Err(e) => self.status_msg = format!("Worktree create failed: {e:#}"),
                }
            }
            "wt-use" => {
                if let Some(wt) = self.resolve_worktree_target(arg) {
                    let p = wt.path.clone();
                    self.action_switch_worktree(p);
                } else {
                    self.status_msg = format!("Worktree '{arg}' not found. See tab 7:Worktrees.");
                }
            }
            "wt-tab" => self.action_open_worktree_terminal(if arg.is_empty() { None } else { Some(arg) }, false),
            "wt-split" => self.action_open_worktree_terminal(if arg.is_empty() { None } else { Some(arg) }, true),
            "wt-clean" => {
                let force = arg.split_whitespace().any(|t| t == "--force" || t == "-f");
                let target = arg
                    .split_whitespace()
                    .find(|t| !t.starts_with('-'))
                    .unwrap_or("");
                if target.is_empty() {
                    self.status_msg = "Usage: :wt-clean <index|branch|name> [--force]".to_string();
                    return;
                }
                let Some(wt) = self.resolve_worktree_target(target) else {
                    self.status_msg = format!("Worktree '{target}' not found.");
                    return;
                };
                if wt.is_main {
                    self.status_msg = "Cannot remove the main worktree.".to_string();
                    return;
                }
                let wt_path = wt.path.clone();
                let wt_branch = wt.branch.clone();
                if worktree::paths_equal(&self.root, &wt_path) {
                    self.root = self.repo_root.clone();
                }
                match worktree::remove_worktree_by_path(&self.repo_root, &wt_path, force) {
                    Ok(()) => {
                        let _ = self.reload();
                        self.status_msg = format!("Removed worktree '{wt_branch}'.");
                    }
                    Err(e) => self.status_msg = format!("Worktree remove failed: {e:#}"),
                }
            }
            "ec-status" => {
                let mut parts = arg.splitn(3, char::is_whitespace);
                let id = parts.next().unwrap_or("").trim();
                let st = parts.next().unwrap_or("").trim();
                let note = parts.next().unwrap_or("").trim();
                if id.is_empty() || st.is_empty() {
                    self.status_msg = "Usage: :ec-status <EC-ID> <needs_human_check|mitigated|verified|out_of_scope> [note]".to_string();
                } else {
                    self.action_set_edge_case_status(id, st, note);
                }
            }
            "u" | "update" | "update-hooks" => self.action_update_hooks(),
            "check-update" => match updater::check_latest_release() {
                Ok(rc) if rc.update_available => {
                    self.status_msg = format!(
                        "Update available: v{} -> {} (:update-binary)",
                        rc.current_version, rc.latest_version
                    );
                }
                Ok(rc) => {
                    self.status_msg = format!(
                        "CLI up to date (v{}, latest {}).",
                        rc.current_version, rc.latest_version
                    );
                }
                Err(e) => self.status_msg = format!("Update check failed: {e:#}"),
            },
            "update-binary" => match updater::update_binary_from_github() {
                Ok(msg) => self.status_msg = msg,
                Err(e) => self.status_msg = format!("Binary update failed: {e:#}"),
            },
            "palette" | "theme" => {
                if arg.trim().is_empty() {
                    self.status_msg = format!(
                        "Active: {} | Available: {}",
                        self.palette.id,
                        valid_tui_palette_names()
                    );
                } else if let Err(e) = self.set_palette(arg, true) {
                    self.status_msg = format!("{e:#}");
                }
            }
            "checkpoint" => {
                let Some(run_id) = self.active_run().map(str::to_string) else {
                    self.status_msg = "No active run for checkpoint.".to_string();
                    return;
                };
                let label = if arg.trim().is_empty() { "tui" } else { arg.trim() };
                match crate::checkpoint::save_checkpoint(&self.root, &run_id, label) {
                    Ok(cp) => {
                        self.status_msg = format!("Saved checkpoint #{} ({})", cp.step, cp.label);
                    }
                    Err(e) => self.status_msg = format!("Checkpoint failed: {e:#}"),
                }
            }
            "rewind" => {
                let Some(run_id) = self.active_run().map(str::to_string) else {
                    self.status_msg = "No active run for rewind.".to_string();
                    return;
                };
                match arg.trim().parse::<usize>() {
                    Ok(step) => match crate::checkpoint::rewind_checkpoint(&self.root, &run_id, step) {
                        Ok(cp) => {
                            let _ = self.reload();
                            self.status_msg = format!("Rewound to checkpoint #{} ({})", cp.step, cp.label);
                        }
                        Err(e) => self.status_msg = format!("Rewind failed: {e:#}"),
                    },
                    Err(_) => self.status_msg = "Usage: :rewind <step-number>".to_string(),
                }
            }
            "strict" => match toggle_bool_yaml_key(&self.root, "strict_gate") {
                Ok(val) => {
                    let _ = self.reload();
                    self.status_msg = format!(
                        "Toggled strict_gate -> {val} in {CONFIG_FILENAME}"
                    );
                }
                Err(e) => self.status_msg = format!("Failed to update {CONFIG_FILENAME}: {e:#}"),
            },
            "lock" => match toggle_bool_yaml_key(&self.root, "enforce_planned_files") {
                Ok(val) => {
                    let _ = self.reload();
                    self.status_msg = format!(
                        "Toggled enforce_planned_files -> {val} in {CONFIG_FILENAME}"
                    );
                }
                Err(e) => self.status_msg = format!("Failed to update {CONFIG_FILENAME}: {e:#}"),
            },
            _ => {
                self.status_msg = format!("Unknown command ':{cmd}'. Press ? for help.");
            }
        }
    }

    fn action_set_active_run(&mut self) {
        let Some(run) = self.selected_run() else {
            self.status_msg = "No run selected.".to_string();
            return;
        };
        let id = run.task_id.clone();
        match state::write_active_run(&self.root, &id) {
            Ok(()) => {
                self.active_run = Some(id.clone());
                self.status_msg = format!("Active run switched to '{id}'.");
            }
            Err(e) => self.status_msg = format!("Failed to set active run: {e:#}"),
        }
    }

    fn action_approve(&mut self, note: &str) {
        let Some(run) = self.selected_run() else {
            self.status_msg = "No run selected.".to_string();
            return;
        };
        if !run.pre_errors.is_empty() {
            self.status_msg = format!(
                "Cannot approve '{}': {} pre-edit error(s)",
                run.task_id,
                run.pre_errors.len()
            );
            return;
        }
        let id = run.task_id.clone();
        let hash = run.hash.clone();
        let approval = Approval {
            task_id: id.clone(),
            dossier_sha256: hash.clone(),
            approved_by: "human".to_string(),
            approved_at: chrono::Utc::now().to_rfc3339(),
            note: note.to_string(),
        };
        let path = state::run_dir(&self.root, &id).join("approval.json");
        match state::write_json(&path, &approval) {
            Ok(()) => {
                let _ = self.reload();
                let short = &hash[..hash.len().min(12)];
                self.status_msg = format!("Approved '{id}' (sha {short}).");
            }
            Err(e) => self.status_msg = format!("Approval write failed: {e:#}"),
        }
    }

    fn render_stage(&self, stage: Stage) -> Result<PathBuf> {
        let run = self
            .selected_run()
            .context("No run selected")?;
        let rdir = state::run_dir(&self.root, &run.task_id);
        let resolved_branding = branding::resolve_branding(
            &self.root,
            self.config.branding.as_ref(),
            None,
            None,
        )?;
        let diffs = diff::collect_diffs(&run.scope)?;
        let sample = format!("{} {}", run.scope.title, run.dossier.problem.description);
        let lang = i18n::resolve_lang(
            None,
            Some(&run.dossier.language),
            Some(&self.config.language),
            &sample,
        );
        let theme = i18n::resolve_theme(None, self.config.branding.as_ref());
        let dry_run: Option<crate::db::DbDryRunReport> =
            state::read_optional_json(&rdir.join("db-dry-run.json")).ok().flatten();
        let memories = crate::memory::query_memory(
            &self.root,
            &run.scope.symbols,
            &run.dossier.proposed_fix.files_to_modify,
            &run.scope.modules,
            Some(&run.scope.task_id),
            5,
        )
        .unwrap_or_default();
        let html = renderer::render_html_with_extras(
            &renderer::RenderContext {
                scope: &run.scope,
                dossier: &run.dossier,
                blast: run.blast.as_ref(),
                live_db: run.live_db.as_ref(),
                audit: run.audit.as_ref(),
                diffs: &diffs,
                snapshots: &run.snapshots,
                branding: &resolved_branding,
                stage,
                dossier_sha: &run.hash,
                approval: run.approval.as_ref(),
                config_project_name: &self.config.display_project_name(&self.root),
                guidelines: &run.guidelines,
                lang,
                theme,
            },
            dry_run.as_ref(),
            &memories,
        );
        let out_path = match stage {
            Stage::PreEdit => rdir.join("01-pre-edit-review.html"),
            Stage::Final => rdir.join("02-final-verification.html"),
        };
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&out_path, html)?;

        let mut meta = state::read_optional_json::<RenderMeta>(&rdir.join("render-meta.json"))?
            .unwrap_or_default();
        let now = chrono::Utc::now().to_rfc3339();
        match stage {
            Stage::PreEdit => {
                meta.pre_edit_html = Some(out_path.to_string_lossy().to_string());
                meta.pre_edit_sha = Some(run.hash.clone());
                meta.pre_edit_rendered_at = Some(now);
            }
            Stage::Final => {
                meta.final_html = Some(out_path.to_string_lossy().to_string());
                meta.final_sha = Some(run.hash.clone());
                meta.final_diff_sha = Some(diffs.diff_sha256.clone());
                meta.final_rendered_at = Some(now);
            }
        }
        state::write_json(&rdir.join("render-meta.json"), &meta)?;
        Ok(out_path)
    }

    fn action_open_html(&mut self, stage_override: Option<Stage>) {
        let Some(run) = self.selected_run() else {
            self.status_msg = "No run selected.".to_string();
            return;
        };
        let stage = stage_override.unwrap_or(if run.dossier.stage == "final" {
            Stage::Final
        } else {
            Stage::PreEdit
        });
        let rdir = state::run_dir(&self.root, &run.task_id);
        let expected_path = match stage {
            Stage::PreEdit => rdir.join("01-pre-edit-review.html"),
            Stage::Final => rdir.join("02-final-verification.html"),
        };
        let html_path = if expected_path.exists() {
            expected_path
        } else {
            match self.render_stage(stage) {
                Ok(p) => p,
                Err(e) => {
                    self.status_msg = format!("Render failed: {e:#}");
                    return;
                }
            }
        };
        match portal::open_in_browser(&html_path) {
            Ok(_) => self.status_msg = format!("Opened {}", html_path.display()),
            Err(e) => self.status_msg = format!("Rendered {}, open failed: {e:#}", html_path.display()),
        }
    }

    fn action_open_portal(&mut self) {
        let resolved_branding = match branding::resolve_branding(
            &self.root,
            self.config.branding.as_ref(),
            None,
            None,
        ) {
            Ok(b) => b,
            Err(e) => {
                self.status_msg = format!("Portal branding error: {e:#}");
                return;
            }
        };
        let project_name = self.config.display_project_name(&self.root);
        let lang = i18n::resolve_lang(None, None, Some(&self.config.language), &project_name);
        let theme = i18n::resolve_theme(None, self.config.branding.as_ref());
        let html = match portal::render_portal_html_with_options(
            &self.root,
            &resolved_branding,
            &project_name,
            lang,
            theme,
        ) {
            Ok(h) => h,
            Err(e) => {
                self.status_msg = format!("Portal render failed: {e:#}");
                return;
            }
        };
        let out_path = state::state_root(&self.root).join("index.html");
        if let Some(parent) = out_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(e) = fs::write(&out_path, html) {
            self.status_msg = format!("Failed to write portal: {e:#}");
            return;
        }
        match portal::open_in_browser(&out_path) {
            Ok(_) => self.status_msg = format!("Opened portal {}", out_path.display()),
            Err(e) => self.status_msg = format!("Built portal, open failed: {e:#}"),
        }
    }

    fn action_scan(&mut self) {
        let Some(run) = self.selected_run() else {
            self.status_msg = "No run selected.".to_string();
            return;
        };
        if run.scope.symbols.is_empty() {
            self.status_msg = "No symbols configured in scope to scan.".to_string();
            return;
        }
        let id = run.task_id.clone();
        let scope = run.scope.clone();
        match scanner::scan_scope(&scope, &scope.symbols, 20, 500, false) {
            Ok(report) => {
                let path = state::run_dir(&self.root, &id).join("blast-radius.json");
                let _ = state::write_json(&path, &report);
                let _ = self.reload();
                self.status_msg = format!(
                    "Scanned '{}' — {} match(es), {} SQL, {} contract [cache {}/{}]",
                    id,
                    report.total_matches,
                    report.sql_findings.len(),
                    report.contract_findings.len(),
                    report.cache_hits,
                    report.cache_misses
                );
            }
            Err(e) => self.status_msg = format!("Scan failed: {e:#}"),
        }
    }

    fn action_verify(&mut self) {
        let Some(run) = self.selected_run() else {
            self.status_msg = "No run selected.".to_string();
            return;
        };
        if self.config.verification.commands.is_empty() {
            self.status_msg = "No verification.commands configured in jujilin.yaml.".to_string();
            return;
        }
        let id = run.task_id.clone();
        match verify::run_verify(&self.root, &id, &self.config.verification.commands) {
            Ok(rec) => {
                let _ = self.reload();
                self.status_msg = format!(
                    "Verify '{}': {} ({} cmd(s))",
                    id,
                    if rec.all_passed { "PASSED" } else { "FAILED" },
                    rec.results.len()
                );
            }
            Err(e) => self.status_msg = format!("Verify failed: {e:#}"),
        }
    }

    fn action_blind_audit_brief(&mut self) {
        let Some(run) = self.selected_run() else {
            self.status_msg = "No run selected.".to_string();
            return;
        };
        let diffs = match diff::collect_diffs(&run.scope) {
            Ok(d) => d,
            Err(e) => {
                self.status_msg = format!("Diff failed: {e:#}");
                return;
            }
        };
        let md = audit::build_blind_audit_brief(
            &run.scope,
            &run.dossier,
            &diffs,
            run.blast.as_ref(),
            run.live_db.as_ref(),
            run.verification.as_ref(),
            &run.snapshots,
        );
        let out_path = state::run_dir(&self.root, &run.task_id)
            .join("briefs")
            .join("blind-audit.md");
        if let Some(parent) = out_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match fs::write(&out_path, md) {
            Ok(()) => self.status_msg = format!("Wrote blind audit brief to {}", out_path.display()),
            Err(e) => self.status_msg = format!("Failed to write brief: {e:#}"),
        }
    }

    fn action_update_hooks(&mut self) {
        match updater::upgrade_workspace(&self.root, false) {
            Ok(rep) => {
                let _ = self.reload();
                self.status_msg = format!(
                    "Upgraded workspace to v{} ({} updated, {} preserved)",
                    env!("CARGO_PKG_VERSION"),
                    rep.updated_files.len(),
                    rep.preserved_files.len()
                );
            }
            Err(e) => self.status_msg = format!("Workspace update failed: {e:#}"),
        }
    }

    fn action_cycle_edge_case_status(&mut self) {
        let Some(run) = self.selected_run() else {
            self.status_msg = "No run selected.".to_string();
            return;
        };
        let Some(ec) = run
            .dossier
            .edge_cases
            .iter()
            .find(|e| e.status == "needs_human_check")
            .or_else(|| run.dossier.edge_cases.first())
        else {
            self.status_msg = "No edge cases in selected run.".to_string();
            return;
        };
        let next = match ec.status.as_str() {
            "needs_human_check" => "mitigated",
            "mitigated" => "verified",
            "verified" => "out_of_scope",
            _ => "needs_human_check",
        };
        let id = ec.id.clone();
        self.action_set_edge_case_status(&id, next, "");
    }

    fn action_set_edge_case_status(&mut self, ec_id: &str, status: &str, note: &str) {
        let valid = matches!(
            status,
            "needs_human_check" | "mitigated" | "verified" | "out_of_scope"
        );
        if !valid {
            self.status_msg = format!(
                "Invalid status '{status}'. Use needs_human_check|mitigated|verified|out_of_scope."
            );
            return;
        }
        let Some(run) = self.selected_run() else {
            self.status_msg = "No run selected.".to_string();
            return;
        };
        let run_id = run.task_id.clone();
        let mut dossier = run.dossier.clone();
        let Some(ec) = dossier.edge_cases.iter_mut().find(|e| e.id == ec_id) else {
            self.status_msg = format!("Edge case '{ec_id}' not found in run '{run_id}'.");
            return;
        };
        ec.status = status.to_string();
        if !note.is_empty() {
            ec.resolution_note = note.to_string();
        }
        let path = state::run_dir(&self.root, &run_id).join("dossier.json");
        match state::write_json(&path, &dossier) {
            Ok(()) => {
                let _ = self.reload();
                self.status_msg = format!(
                    "Updated {ec_id} -> {status} (approval hash changed; re-render & re-approve)"
                );
            }
            Err(e) => self.status_msg = format!("Failed to update {ec_id}: {e:#}"),
        }
    }

    fn resolve_worktree_target(&self, raw: &str) -> Option<&WorktreeEntry> {
        let q = raw.trim();
        if q.is_empty() {
            return self.worktrees.get(self.selected_worktree);
        }
        if let Ok(idx) = q.parse::<usize>()
            && let Some(wt) = self.worktrees.get(idx)
        {
            return Some(wt);
        }
        self.worktrees.iter().find(|w| {
            w.branch == q
                || w.branch == format!("jujilin/{q}")
                || w.path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == q)
        })
    }

    fn action_switch_worktree(&mut self, target_path: PathBuf) {
        self.root = target_path.clone();
        self.selected_run = 0;
        self.detail_scroll = 0;
        self.available_release = None;
        match self.reload() {
            Ok(()) => {
                let branch = self
                    .worktrees
                    .iter()
                    .find(|w| worktree::paths_equal(&w.path, &target_path))
                    .map(|w| w.branch.as_str())
                    .unwrap_or("worktree");
                self.status_msg = format!("Switched to worktree '{branch}' ({})", target_path.display());
            }
            Err(e) => self.status_msg = format!("Failed to switch worktree: {e:#}"),
        }
    }

    fn action_cycle_worktree(&mut self, delta: isize) {
        if self.worktrees.len() <= 1 {
            self.status_msg = "Only 1 worktree found. Use :wt-create <task> to add one.".to_string();
            return;
        }
        let cur = self
            .worktrees
            .iter()
            .position(|w| worktree::paths_equal(&w.path, &self.root))
            .unwrap_or(self.selected_worktree);
        let len = self.worktrees.len() as isize;
        let next = ((cur as isize + delta) % len + len) % len;
        let path = self.worktrees[next as usize].path.clone();
        self.action_switch_worktree(path);
    }

    fn action_open_worktree_terminal(&mut self, target: Option<&str>, split_pane: bool) {
        let Some(wt) = (match target {
            Some(t) => self.resolve_worktree_target(t),
            None => self.worktrees.get(self.selected_worktree),
        }) else {
            self.status_msg = "No worktree selected.".to_string();
            return;
        };
        let path = wt.path.clone();
        match worktree::open_worktree_in_terminal(&path, split_pane) {
            Ok(msg) => self.status_msg = msg,
            Err(e) => self.status_msg = format!("Open terminal failed: {e:#}"),
        }
    }
}

/// Toggle a top-level boolean key (`strict_gate` or `enforce_planned_files`) in `jujilin.yaml`
/// while preserving comments and surrounding formatting.
pub fn toggle_bool_yaml_key(root: &Path, key: &str) -> Result<bool> {
    let path = root.join(CONFIG_FILENAME);
    if !path.exists() {
        bail!("{CONFIG_FILENAME} not found in {}", root.display());
    }
    let content = fs::read_to_string(&path)
        .with_context(|| format!("Failed to read {}", path.display()))?;
    let prefix = format!("{key}:");
    let mut found = false;
    let mut new_val = true;
    let mut out_lines = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim_start();
        if !found && line == trimmed && trimmed.starts_with(&prefix) {
            let rest = trimmed[prefix.len()..].trim();
            let current = rest.starts_with("true");
            new_val = !current;
            out_lines.push(format!("{key}: {new_val}"));
            found = true;
        } else {
            out_lines.push(line.to_string());
        }
    }

    if !found {
        out_lines.push(format!("{key}: {new_val}"));
    }

    let mut updated = out_lines.join("\n");
    if content.ends_with('\n') || !updated.ends_with('\n') {
        updated.push('\n');
    }
    fs::write(&path, updated).with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(new_val)
}

pub fn run_tui(root: &Path) -> Result<()> {
    run_tui_with_palette(root, None)
}

pub fn run_tui_with_palette(root: &Path, cli_palette: Option<&str>) -> Result<()> {
    let mut app = AppState::new(root)?;
    if let Some(pal) = cli_palette.map(str::trim).filter(|s| !s.is_empty()) {
        app.set_palette(pal, false)?;
    }
    let update_rx = updater::spawn_background_update_check(&app.config.updates);
    let mut guard = TerminalGuard::enter()?;
    let mut last_refresh = Instant::now();

    while !app.should_quit() {
        if let Some(rx) = &update_rx
            && let Ok(rc) = rx.try_recv()
        {
            if rc.update_available {
                app.status_msg = format!(
                    "New version {} available (current v{}) — press U or :update-binary",
                    rc.latest_version, rc.current_version
                );
            }
            app.available_release = Some(rc);
        }

        guard.terminal.draw(|f| draw_ui(f, &app))?;

        if event::poll(POLL_INTERVAL)?
            && let Event::Key(key) = event::read()?
        {
            app.handle_key(key);
        }

        if app.mode == InputMode::Normal && last_refresh.elapsed() >= AUTO_REFRESH_INTERVAL {
            let _ = app.reload();
            last_refresh = Instant::now();
        }
    }

    Ok(())
}

fn draw_ui(f: &mut Frame, app: &AppState) {
    let pal = app.palette;
    if pal.bg != Color::Reset {
        f.render_widget(
            Block::default().style(Style::default().bg(pal.bg).fg(pal.fg)),
            f.area(),
        );
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(2),
        ])
        .split(f.area());

    draw_header(f, app, chunks[0]);
    draw_body(f, app, chunks[1]);
    draw_footer(f, app, chunks[2]);

    match app.mode {
        InputMode::Help => draw_help_overlay(f, pal),
        InputMode::ConfirmApprove => draw_confirm_approve_overlay(f, app),
        InputMode::ConfirmUpdate => draw_confirm_update_overlay(f, app),
        _ => {}
    }
}

fn draw_header(f: &mut Frame, app: &AppState, area: Rect) {
    let pal = app.palette;
    let project = app.config.display_project_name(&app.root);
    let strict_style = if app.config.strict_gate {
        Style::default()
            .fg(pal.on_pill)
            .bg(pal.ok)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(pal.muted)
    };
    let lock_style = if app.config.enforce_planned_files {
        Style::default()
            .fg(pal.on_pill)
            .bg(pal.primary)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(pal.muted)
    };

    let mut spans = vec![
        Span::styled(
            format!(" jujilin v{} ", env!("CARGO_PKG_VERSION")),
            Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("| {project} | "), Style::default().fg(pal.fg)),
        Span::styled(
            if app.config.strict_gate { " STRICT:ON " } else { "STRICT:off" },
            strict_style,
        ),
        Span::raw(" "),
        Span::styled(
            if app.config.enforce_planned_files { " LOCK:ON " } else { "LOCK:off" },
            lock_style,
        ),
    ];

    if let Some(run) = app.selected_run() {
        let (badge, _) = run.gate_badge();
        let color = match badge {
            "VERIFIED" => pal.ok,
            "APPROVED" => pal.primary,
            "READY" => pal.warn,
            _ => pal.bad,
        };
        spans.push(Span::styled(format!(" | run: {} ", run.task_id), Style::default().fg(pal.fg)));
        spans.push(Span::styled(
            format!(" {badge} "),
            Style::default()
                .fg(pal.on_pill)
                .bg(color)
                .add_modifier(Modifier::BOLD),
        ));
    } else {
        spans.push(Span::styled(
            " | no runs found ",
            Style::default().fg(pal.muted),
        ));
    }
    if pal.id != "default" {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            format!(" {} ", pal.label),
            Style::default().fg(pal.accent).add_modifier(Modifier::BOLD),
        ));
    }
    if app.worktrees.len() > 1 {
        let pos = app
            .worktrees
            .iter()
            .position(|w| worktree::paths_equal(&w.path, &app.root))
            .unwrap_or(0);
        let branch = &app.worktrees[pos].branch;
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            format!(" wt:{branch} ({}/{}) ", pos + 1, app.worktrees.len()),
            Style::default()
                .fg(pal.on_pill)
                .bg(pal.warn)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if app.workspace_status.needs_update {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            " UPDATE HOOKS ",
            Style::default()
                .fg(pal.on_pill)
                .bg(pal.warn)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(rc) = app.available_release.as_ref().filter(|r| r.update_available) {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            format!(" NEW {} ", rc.latest_version),
            Style::default()
                .fg(pal.on_pill)
                .bg(pal.accent)
                .add_modifier(Modifier::BOLD),
        ));
    }

    let header = Paragraph::new(Line::from(spans)).block(
        Block::default()
            .borders(Borders::ALL)
            .style(Style::default().bg(pal.bg).fg(pal.fg))
            .border_style(Style::default().fg(pal.muted)),
    );
    f.render_widget(header, area);
}

fn draw_body(f: &mut Frame, app: &AppState, area: Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(28), Constraint::Percentage(72)])
        .split(area);

    draw_runs_list(f, app, cols[0]);
    draw_detail_pane(f, app, cols[1]);
}

fn draw_runs_list(f: &mut Frame, app: &AppState, area: Rect) {
    let pal = app.palette;
    let border_color = if app.focus == Pane::Runs {
        pal.primary
    } else {
        pal.muted
    };
    let title = if app.search_query.is_empty() {
        format!(" Runs ({}) ", app.filtered_indices.len())
    } else {
        format!(
            " Runs ({}/{}) /{}/ ",
            app.filtered_indices.len(),
            app.runs.len(),
            app.search_query
        )
    };

    let items: Vec<ListItem> = app
        .filtered_indices
        .iter()
        .map(|&idx| {
            let r = &app.runs[idx];
            let active_mark = if app.active_run.as_deref() == Some(r.task_id.as_str()) {
                "*"
            } else {
                " "
            };
            let risk_color = match r.dossier.risk_level.as_str() {
                "CRITICAL" | "HIGH" => pal.bad,
                "MEDIUM" => pal.warn,
                _ => pal.ok,
            };
            let icon_color = match r.approval_state {
                ApprovalState::Approved => pal.ok,
                ApprovalState::Stale => pal.warn,
                ApprovalState::Pending => pal.muted,
            };
            let line = Line::from(vec![
                Span::styled(
                    format!("{active_mark}{} ", r.approval_icon()),
                    Style::default().fg(icon_color),
                ),
                Span::styled(
                    r.task_id.clone(),
                    Style::default().fg(pal.fg).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(
                    format!("[{}]", r.dossier.risk_level),
                    Style::default().fg(risk_color),
                ),
            ]);
            ListItem::new(line)
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .style(Style::default().bg(pal.bg).fg(pal.fg))
                .border_style(Style::default().fg(border_color)),
        )
        .highlight_style(
            Style::default()
                .bg(pal.surface)
                .fg(pal.fg)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    let mut list_state = ListState::default();
    if !app.filtered_indices.is_empty() {
        list_state.select(Some(app.selected_run));
    }
    f.render_stateful_widget(list, area, &mut list_state);
}

fn draw_detail_pane(f: &mut Frame, app: &AppState, area: Rect) {
    let pal = app.palette;
    let border_color = if app.focus == Pane::Detail {
        pal.primary
    } else {
        pal.muted
    };
    let inner_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(4)])
        .split(area);

    let tab_titles: Vec<Line> = DetailTab::ALL
        .iter()
        .map(|t| Line::from(t.title()))
        .collect();
    let tabs = Tabs::new(tab_titles)
        .select(app.tab as usize)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .style(Style::default().bg(pal.bg).fg(pal.fg))
                .border_style(Style::default().fg(border_color))
                .title(" Detail "),
        )
        .highlight_style(
            Style::default()
                .fg(pal.primary)
                .add_modifier(Modifier::BOLD),
        )
        .divider(" | ");
    f.render_widget(tabs, inner_chunks[0]);

    let content_lines = if app.tab == DetailTab::Worktrees {
        build_worktrees_lines(app)
    } else {
        match app.selected_run() {
            Some(run) => build_detail_lines(run, app.tab, pal),
            None => vec![
                Line::from("No run selected."),
                Line::from(""),
                Line::from("Run `jujilin init --task <id> --title \"...\"` to create your first verification run."),
            ],
        }
    };

    let body = Paragraph::new(content_lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .style(Style::default().bg(pal.bg).fg(pal.fg))
                .border_style(Style::default().fg(border_color)),
        )
        .wrap(Wrap { trim: false })
        .scroll((app.detail_scroll, 0));
    f.render_widget(body, inner_chunks[1]);
}

fn build_detail_lines(run: &RunSnapshot, tab: DetailTab, pal: &TuiPalette) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let short_sha = &run.hash[..run.hash.len().min(12)];

    match tab {
        DetailTab::Overview => {
            lines.push(Line::from(vec![
                Span::styled("Task:     ", Style::default().add_modifier(Modifier::BOLD)),
                Span::raw(format!("{} — {}", run.task_id, run.scope.title)),
            ]));
            lines.push(Line::from(vec![
                Span::styled("Stage:    ", Style::default().add_modifier(Modifier::BOLD)),
                Span::raw(format!("{}   Risk: {}   SHA: {short_sha}", run.dossier.stage, run.dossier.risk_level)),
            ]));
            lines.push(Line::from(vec![
                Span::styled("Approval: ", Style::default().add_modifier(Modifier::BOLD)),
                Span::raw(match &run.approval {
                    Some(a) if run.approval_state == ApprovalState::Approved => {
                        format!("APPROVED by {} ({})", a.approved_by, a.approved_at)
                    }
                    Some(a) => format!("STALE (approved {})", &a.dossier_sha256[..a.dossier_sha256.len().min(12)]),
                    None => "PENDING".to_string(),
                }),
            ]));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "Problem",
                Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(run.dossier.problem.description.clone()));
            if !run.dossier.problem.acceptance_criteria.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "Acceptance Criteria",
                    Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
                )));
                for ac in &run.dossier.problem.acceptance_criteria {
                    lines.push(Line::from(format!("  • {ac}")));
                }
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("Pre-edit Validation ({} error(s))", run.pre_errors.len()),
                Style::default()
                    .fg(if run.pre_errors.is_empty() { pal.ok } else { pal.bad })
                    .add_modifier(Modifier::BOLD),
            )));
            for err in &run.pre_errors {
                lines.push(Line::from(format!("  ✗ {err}")));
            }
            if !run.dossier.diagnostic.root_cause.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    "Root Cause",
                    Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::from(run.dossier.diagnostic.root_cause.clone()));
            }
            if let Some(rr) = &run.risk_report {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    format!(
                        "Diff-Risk Score: {} ({})",
                        rr.score, rr.recommended_risk
                    ),
                    Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
                )));
                for h in &rr.hotspots {
                    lines.push(Line::from(format!(
                        "  ! hotspot: {} ({} commits)",
                        h.path, h.commits
                    )));
                }
                for v in &rr.budget_violations {
                    lines.push(Line::from(Span::styled(
                        format!("  ✗ budget: {v}"),
                        Style::default().fg(pal.bad),
                    )));
                }
            }
            if !run.guidelines.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    format!("Project Guidelines ({})", run.guidelines.len()),
                    Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
                )));
                for g in &run.guidelines {
                    lines.push(Line::from(format!("  • [{}] {}", g.scope_label, g.title)));
                }
            }
        }
        DetailTab::Workflow => {
            lines.push(Line::from(vec![
                Span::styled("Entry point: ", Style::default().add_modifier(Modifier::BOLD)),
                Span::raw(run.dossier.workflow_map.entry_point.clone()),
            ]));
            lines.push(Line::from(""));
            if run.dossier.workflow_map.steps.is_empty() {
                lines.push(Line::from("No workflow steps recorded yet."));
            } else {
                for step in &run.dossier.workflow_map.steps {
                    lines.push(Line::from(vec![
                        Span::styled(
                            format!("{}. [{}] ", step.order, step.layer),
                            Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(format!("{} ({})", step.component, step.location)),
                    ]));
                    if !step.inputs.is_empty() {
                        lines.push(Line::from(format!("     in:  {}", step.inputs)));
                    }
                    if !step.defaults_and_transforms.is_empty() {
                        lines.push(Line::from(format!("     xform: {}", step.defaults_and_transforms)));
                    }
                    if !step.outputs_and_side_effects.is_empty() {
                        lines.push(Line::from(format!("     out: {}", step.outputs_and_side_effects)));
                    }
                }
            }
        }
        DetailTab::Impacts => {
            lines.push(Line::from(Span::styled(
                format!("External Repo Impacts ({})", run.dossier.external_impacts.len()),
                Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
            )));
            if run.dossier.external_impacts.is_empty() {
                lines.push(Line::from("  None declared."));
            }
            for imp in &run.dossier.external_impacts {
                let mark = if imp.checked { "✓" } else { "○" };
                lines.push(Line::from(format!(
                    "  {mark} {} [{}] coupling: {}",
                    imp.project, imp.risk, imp.coupling
                )));
                if !imp.analysis.is_empty() {
                    lines.push(Line::from(format!("     {}", imp.analysis)));
                }
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "Blast-Radius Scan",
                Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
            )));
            if let Some(b) = &run.blast {
                lines.push(Line::from(format!(
                    "  repos={} matches={} sql={} contract={} call_graph={} cache={}/{}",
                    b.repos_scanned,
                    b.total_matches,
                    b.sql_findings.len(),
                    b.contract_findings.len(),
                    b.call_graph.len(),
                    b.cache_hits,
                    b.cache_misses
                )));
            } else {
                lines.push(Line::from("  Not scanned yet (press s to run scan)."));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "Live DB Objects",
                Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
            )));
            if let Some(db) = &run.live_db {
                lines.push(Line::from(format!(
                    "  databases={} objects={} cache_hits={}",
                    db.databases_inspected,
                    db.objects.len(),
                    db.cache_hits
                )));
                for obj in db.objects.iter().take(20) {
                    lines.push(Line::from(format!(
                        "  • [{}] {}.{} ({})",
                        obj.kind, obj.schema, obj.name, obj.parent_table
                    )));
                }
            } else {
                lines.push(Line::from("  No live DB report (run `jujilin db inspect`)."));
            }
        }
        DetailTab::EdgeCases => {
            lines.push(Line::from(Span::styled(
                format!("Edge Cases ({})", run.dossier.edge_cases.len()),
                Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(""));
            for ec in &run.dossier.edge_cases {
                let sample = format!("{} {}", run.scope.title, run.dossier.problem.description);
                let lang = i18n::resolve_lang(None, Some(&run.dossier.language), None, &sample);
                let status_human = lang.edge_status_label(&ec.status);
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{} [{}] ({}) ", ec.id, lang.risk_label(&ec.severity), status_human),
                        Style::default().fg(pal.warn).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(ec.title.clone()),
                ]));
                if !ec.scenario.is_empty() {
                    lines.push(Line::from(format!("  scenario:   {}", ec.scenario)));
                }
                if !ec.context.is_empty() {
                    lines.push(Line::from(format!("  context:    {}", ec.context)));
                }
                if !ec.example.is_empty() {
                    lines.push(Line::from(format!("  example:    {}", ec.example)));
                }
                if !ec.expected_behavior.is_empty() {
                    lines.push(Line::from(format!("  expected:   {}", ec.expected_behavior)));
                }
                if !ec.references.is_empty() {
                    lines.push(Line::from(format!("  refs:       {}", ec.references.join(", "))));
                }
                if !ec.mitigation.is_empty() {
                    lines.push(Line::from(format!("  mitigation: {}", ec.mitigation)));
                }
                lines.push(Line::from(""));
            }
        }
        DetailTab::DiffVerify => {
            lines.push(Line::from(Span::styled(
                "Proposed Fix Files",
                Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
            )));
            if run.dossier.proposed_fix.files_to_modify.is_empty() {
                lines.push(Line::from("  None listed."));
            } else {
                for f in &run.dossier.proposed_fix.files_to_modify {
                    lines.push(Line::from(format!("  • {f}")));
                }
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "Verification Results",
                Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
            )));
            if let Some(v) = &run.verification {
                lines.push(Line::from(format!(
                    "  status={} diff_sha={} ran_at={}",
                    if v.all_passed { "PASSED" } else { "FAILED" },
                    &v.diff_sha256[..v.diff_sha256.len().min(12)],
                    v.ran_at
                )));
                for r in &v.results {
                    lines.push(Line::from(format!(
                        "  [exit={} | {}ms] {}",
                        r.exit_code, r.duration_ms, r.command
                    )));
                }
            } else {
                lines.push(Line::from("  Not verified yet (press v to run verify)."));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("Snapshots ({})", run.snapshots.len()),
                Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
            )));
            for sn in &run.snapshots {
                lines.push(Line::from(format!(
                    "  • {} — {} (before exit={}, after exit={})",
                    sn.name,
                    if sn.changed { "CHANGED" } else { "UNCHANGED" },
                    sn.before_exit_code,
                    sn.after_exit_code
                )));
            }
            if !run.diffs.files.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    format!(
                        "Working-Tree Diff ({} file(s), +{} / -{})",
                        run.diffs.files.len(),
                        run.diffs.total_additions,
                        run.diffs.total_deletions
                    ),
                    Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
                )));
                for fd in &run.diffs.files {
                    lines.push(Line::from(Span::styled(
                        format!("  [{}] {} (+{}/-{})", fd.repo, fd.path, fd.additions, fd.deletions),
                        Style::default().fg(pal.warn).add_modifier(Modifier::BOLD),
                    )));
                    let mut shown = 0usize;
                    for hunk in &fd.hunks {
                        if shown >= 120 {
                            lines.push(Line::from("    ... (truncated)"));
                            break;
                        }
                        lines.push(Line::from(Span::styled(
                            format!("    {}", hunk.header),
                            Style::default().fg(pal.primary),
                        )));
                        shown += 1;
                        for dl in &hunk.lines {
                            if shown >= 120 {
                                break;
                            }
                            let (prefix, style) = match dl.kind {
                                LineKind::Add => ("+", Style::default().fg(pal.ok)),
                                LineKind::Del => ("-", Style::default().fg(pal.bad)),
                                LineKind::Context => (" ", Style::default().fg(pal.fg)),
                            };
                            lines.push(Line::from(Span::styled(
                                format!("    {prefix}{}", dl.text),
                                style,
                            )));
                            shown += 1;
                        }
                    }
                }
            }
        }
        DetailTab::Worktrees => {}
        DetailTab::Audit => {
            lines.push(Line::from(Span::styled(
                "Independent Audit",
                Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
            )));
            if let Some(a) = &run.audit {
                lines.push(Line::from(format!(
                    "  verdict={} mode={} reviewer={} at={}",
                    a.verdict, a.mode, a.reviewer, a.audited_at
                )));
                lines.push(Line::from(format!("  summary: {}", a.summary)));
                if !a.findings.is_empty() {
                    lines.push(Line::from(""));
                    lines.push(Line::from("  Findings:"));
                    for fd in &a.findings {
                        lines.push(Line::from(format!(
                            "    [{}] {} @ {} — {}",
                            fd.severity, fd.category, fd.location, fd.description
                        )));
                    }
                }
            } else {
                lines.push(Line::from("  No independent audit recorded yet."));
                lines.push(Line::from("  Press b to write briefs/blind-audit.md."));
            }
        }
    }

    lines
}

fn draw_footer(f: &mut Frame, app: &AppState, area: Rect) {
    let pal = app.palette;
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    let status_line = Paragraph::new(Line::from(Span::styled(
        format!(" {}", app.status_msg),
        Style::default().fg(pal.fg).bg(pal.bg),
    )));
    f.render_widget(status_line, rows[0]);

    let (pill_text, pill_bg, tail) = match app.mode {
        InputMode::Normal => (
            " NORMAL ",
            pal.primary,
            " j/k:move  h/l:tab  1-7:jump  w:wt  P:palette  /:filter  ::cmd  a:approve  u:update  ?:help  q:quit",
        ),
        InputMode::Search => (" SEARCH /", pal.warn, ""),
        InputMode::Command => (" COMMAND :", pal.accent, ""),
        InputMode::Help => (" HELP ", pal.ok, " Press ? or Esc to close"),
        InputMode::ConfirmApprove => (
            " APPROVE? ",
            pal.bad,
            " Press y/Enter to approve, n/Esc to cancel",
        ),
        InputMode::ConfirmUpdate => (
            " UPDATE? ",
            pal.warn,
            " Press y/Enter to upgrade hooks/skills/config, n/Esc to cancel",
        ),
    };

    let mut spans = vec![Span::styled(
        pill_text,
        Style::default()
            .fg(pal.on_pill)
            .bg(pill_bg)
            .add_modifier(Modifier::BOLD),
    )];

    match app.mode {
        InputMode::Search => {
            spans.push(Span::styled(format!(" {}", app.search_query), Style::default().fg(pal.fg)));
        }
        InputMode::Command => {
            spans.push(Span::styled(format!(" {}", app.cmd_input), Style::default().fg(pal.fg)));
        }
        _ => {
            spans.push(Span::styled(tail, Style::default().fg(pal.muted)));
        }
    }

    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(pal.bg)),
        rows[1],
    );
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vert[1])[1]
}

fn build_worktrees_lines(app: &AppState) -> Vec<Line<'static>> {
    let pal = app.palette;
    let mut lines = Vec::new();
    lines.push(Line::from(Span::styled(
        format!("Git Worktrees ({})", app.worktrees.len()),
        Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(Span::styled(
        "Enter:switch  [/]:cycle  t:WT tab  T:WT split  :wt-create <task>  :wt-clean <t> [--force]",
        Style::default().fg(pal.muted),
    )));
    lines.push(Line::from(""));

    if app.worktrees.is_empty() {
        lines.push(Line::from("  No git worktrees detected in this directory."));
        return lines;
    }

    for (idx, wt) in app.worktrees.iter().enumerate() {
        let cursor = if idx == app.selected_worktree { "▸" } else { " " };
        let active = if worktree::paths_equal(&wt.path, &app.root) {
            "*"
        } else {
            " "
        };
        let role = if wt.is_main { "[MAIN]" } else { "[WT]  " };
        let dirty_lbl = if wt.is_dirty { "*dirty" } else { "clean " };
        let dirty_color = if wt.is_dirty { pal.warn } else { pal.ok };
        let active_run = wt
            .active_run
            .as_deref()
            .map(|r| format!(" active={r}"))
            .unwrap_or_default();

        lines.push(Line::from(vec![
            Span::styled(
                format!("{cursor}{active} {idx}: {role} "),
                Style::default().fg(if idx == app.selected_worktree {
                    pal.primary
                } else {
                    pal.fg
                }),
            ),
            Span::styled(
                wt.branch.clone(),
                Style::default().fg(pal.fg).add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!(" ({}) ", wt.head)),
            Span::styled(dirty_lbl, Style::default().fg(dirty_color)),
            Span::raw(format!("  runs={}{active_run}", wt.runs_count)),
        ]));
        lines.push(Line::from(Span::styled(
            format!("      {}", wt.path.display()),
            Style::default().fg(pal.muted),
        )));
    }
    lines
}

fn draw_help_overlay(f: &mut Frame, pal: &TuiPalette) {
    let area = centered_rect(70, 74, f.area());
    f.render_widget(Clear, area);
    let lines = vec![
        Line::from(Span::styled(
            "jujilin TUI — Vim Keybindings & Commands",
            Style::default().fg(pal.primary).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from("  j/k, Up/Down       Move selection / scroll detail"),
        Line::from("  Ctrl+d/u, PgDn/Up  Half-page jump"),
        Line::from("  gg / G             Jump to top / bottom"),
        Line::from("  h/l, Left/Right    Switch pane / previous or next tab"),
        Line::from("  Tab / Shift+Tab    Toggle focus / previous tab"),
        Line::from("  1..7               Jump directly to detail tab"),
        Line::from("  Enter              Set active run (Runs) / open HTML (Detail)"),
        Line::from("  /                  Live filter runs"),
        Line::from("  :                  Enter ex-command mode"),
        Line::from("  a                  Approve selected run (with confirmation)"),
        Line::from("  o / p / P          Open HTML book / portal / cycle TUI palette"),
        Line::from("  s / v / b          Scan blast radius / verify / blind audit brief"),
        Line::from("  e (Edge Cases tab) Cycle edge-case status (invalidates hash)"),
        Line::from("  w / [ / ]          Worktrees tab / switch prev or next worktree"),
        Line::from("  t / T (WT tab)     Open worktree in same WT tab / split pane"),
        Line::from("  u / U / r / q      Upgrade hooks / update CLI binary / reload / quit"),
        Line::from(""),
        Line::from("  Ex-commands: :q :use [id] :approve [note] :render [pre|final]"),
        Line::from("               :open [pre|final|portal] :scan :verify :audit"),
        Line::from("               :palette [name] :ec-status <id> <status> [note]"),
        Line::from("               :wt-create <task> [branch] [base] :wt-use <t>"),
        Line::from("               :wt-tab [t] :wt-split [t] :wt-clean <t> [--force]"),
        Line::from("               :update :update-hooks :check-update :update-binary"),
        Line::from("               :checkpoint [label] :rewind <step>"),
        Line::from("               :strict :lock :r :h"),
    ];
    let popup = Paragraph::new(lines)
        .block(
            Block::default()
                .title(" Help (? / Esc to close) ")
                .borders(Borders::ALL)
                .style(Style::default().bg(pal.bg).fg(pal.fg))
                .border_style(Style::default().fg(pal.ok)),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(popup, area);
}

fn draw_confirm_approve_overlay(f: &mut Frame, app: &AppState) {
    let pal = app.palette;
    let area = centered_rect(54, 24, f.area());
    f.render_widget(Clear, area);
    let (id, sha) = app
        .selected_run()
        .map(|r| (r.task_id.as_str(), &r.hash[..r.hash.len().min(12)]))
        .unwrap_or(("?", "?"));
    let lines = vec![
        Line::from(format!("Approve run '{id}' bound to SHA {sha}?")),
        Line::from(""),
        Line::from("  [y / Enter] Confirm approval"),
        Line::from("  [n / Esc]   Cancel"),
    ];
    let popup = Paragraph::new(lines)
        .block(
            Block::default()
                .title(" Confirm Human Approval ")
                .borders(Borders::ALL)
                .style(Style::default().bg(pal.bg).fg(pal.fg))
                .border_style(Style::default().fg(pal.bad)),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(popup, area);
}

fn draw_confirm_update_overlay(f: &mut Frame, app: &AppState) {
    let pal = app.palette;
    let area = centered_rect(68, 42, f.area());
    f.render_widget(Clear, area);
    let mut lines = vec![
        Line::from(format!(
            "Non-destructively upgrade workspace hooks/skills/config to v{}?",
            app.workspace_status.current_version
        )),
        Line::from(""),
    ];
    if app.workspace_status.reasons.is_empty() {
        lines.push(Line::from("  Workspace appears up to date; re-sync anyway?"));
    } else {
        for r in &app.workspace_status.reasons {
            lines.push(Line::from(format!("  • {r}")));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from("  (Preserves custom hooks, AGENTS.md, and existing jujilin.yaml comments.)"));
    lines.push(Line::from("  [y / Enter] Upgrade now   [n / Esc] Cancel"));
    let popup = Paragraph::new(lines)
        .block(
            Block::default()
                .title(" Upgrade Workspace Hooks ")
                .borders(Borders::ALL)
                .style(Style::default().bg(pal.bg).fg(pal.fg))
                .border_style(Style::default().fg(pal.warn)),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(popup, area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tui_palettes_resolve_aliases_cycle_and_apply_via_ex_command() {
        assert_eq!(find_tui_palette("catpuccin").unwrap().id, "catppuccin");
        assert_eq!(find_tui_palette("mocha").unwrap().id, "catppuccin");
        assert_eq!(find_tui_palette("latte").unwrap().id, "catppuccin-latte");
        assert_eq!(find_tui_palette("tokyo").unwrap().id, "tokyo-night");
        assert_eq!(find_tui_palette("RosePine").unwrap().id, "rose-pine");
        assert_eq!(find_tui_palette("onedark").unwrap().id, "one-dark");
        assert!(find_tui_palette("unknown-theme").is_none());

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join(CONFIG_FILENAME),
            "project:\n  name: erp\ntui:\n  palette: \"catppuccin\"\n",
        )
        .unwrap();

        let mut app = AppState::new(root).unwrap();
        assert_eq!(app.palette().id, "catppuccin");

        // Switch via :palette command (without persisting to real HOME).
        app.set_palette("tokyo", false).unwrap();
        assert_eq!(app.palette().id, "tokyo-night");

        // Cycling advances cleanly through TUI_PALETTES.
        let before = app.palette().id;
        app.cycle_palette(false);
        assert_ne!(app.palette().id, before);

        // Invalid palette returns error listing valid names.
        let err = app.set_palette("bogus", false).unwrap_err();
        assert!(err.to_string().contains("catppuccin"));
        assert!(err.to_string().contains("tokyo-night"));
    }
}
