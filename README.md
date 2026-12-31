# jujilin

A general-purpose, stack-agnostic **verification and change-control harness** built in Rust for large monoliths, multi-monolith systems, and microservice fleets.

`jujilin` enforces a strict pre-edit investigation workflow, tracks intervening **external repositories**, runs deterministic multi-repo blast-radius + SQL/stored-procedure/contract + streaming 2-hop call-graph scans, introspects **live databases** (read-only with TTL caching), generates isolated per-repo subagent briefs, supports **unbiased blind audits** of prior agent work, hardens AI agent edits (file tools **and** mutating shell commands), and compiles **self-contained offline mdBook-style HTML verification books**—optionally branded with your company logo, favicon, and automatically extracted WCAG AA-safe colors.

## Install

### Windows (One-Line PowerShell Installer)

```powershell
irm https://raw.githubusercontent.com/OsqY/jujilin/main/install.ps1 | iex
```

Or download `jujilin-v*-x86_64-pc-windows-msvc.zip` from **[GitHub Releases](https://github.com/OsqY/jujilin/releases/latest)**, extract `jujilin.exe`, and **double-click it** (it launches an interactive installer that copies itself to `%LOCALAPPDATA%\jujilin\bin` and adds it to your User `PATH`). You can also run `jujilin.exe self-install` from a terminal.

### Prebuilt Binaries (Linux / macOS / Windows)

Download from **[GitHub Releases](https://github.com/OsqY/jujilin/releases/latest)** (`x86_64-pc-windows-msvc.zip`, `x86_64-unknown-linux-gnu.tar.gz`, `aarch64-apple-darwin.tar.gz`, plus `SHA256SUMS.txt`).

### From Source (Cargo)

```bash
# Install directly from GitHub
cargo install --git https://github.com/OsqY/jujilin

# Or build/install from a local clone
cargo install --path .
```

## How It Works

You set `jujilin` up **once per repo**. After that, your AI agent drives the investigation, scans, briefs, verification, and HTML books automatically while you step in at the review/approval checkpoint.

```mermaid
sequenceDiagram
    actor You
    participant Agent as AI Agent
    participant Gate as jujilin Hooks

    Note over You,Gate: ONE-TIME SETUP (jujilin setup + jujilin.yaml)
    You->>Agent: Task prompt (+ any external repos)
    Agent->>Gate: init + scan + db inspect + brief --all
    Note over Gate: File edits & mutating shell cmds BLOCKED
    Agent->>You: Renders 01-pre-edit-review.html (mdBook)
    You->>Gate: jujilin approve --run <id> --sha <hash>
    Agent->>Agent: Implements fix + verify + snapshot after
    Agent->>Gate: Stop hook verifies diff SHA & final HTML
    Agent->>You: Delivers 02-final-verification.html
```

## Quick Start

```bash
cd /path/to/your-project

# 1. One-time setup (use --local-only to hide jujilin files in .git/info/exclude without touching .gitignore)
jujilin setup --adapter all --local-only
jujilin doctor

# 2. Initialize a task run (include any intervening external repos)
jujilin init \
  --task ord-142 \
  --title "Fix omitted fields overwriting defaults" \
  --module orders \
  --symbol discount_rate \
  --external-repo notifier=../notifier-service

# 3. Deterministic scan + optional live DB introspection + isolated per-repo briefs
jujilin scan
jujilin db inspect --engine postgres --dsn-env JUJILIN_DB_DSN --name prod_ro
jujilin brief --all

# 4. Populate dossier.json atomically (safe for parallel subagents)
jujilin record problem --description "..." --risk HIGH
jujilin record step --layer http --component OrderController --location src/orders.rs:42
jujilin record diagnostic --root-cause "..." --proof "..."
jujilin record impact --project notifier --risk LOW --analysis "..."
jujilin record edge-case --id EC-01 --title "..." --scenario "..." --mitigation "..."
jujilin record fix --strategy "..." --file src/orders.rs

# 5. Validate, render & review the pre-edit HTML book
jujilin validate --stage pre-edit
jujilin render --stage pre-edit
jujilin open --stage pre-edit

# 6. Approve (hash-locked to the exact reviewed plan)
jujilin approve --run ord-142 --sha <sha>

# 7. After editing: verify (bound to git diff SHA), snapshot diff & render final book
jujilin verify --cmd "cargo test" --cmd "notifier::npm test"
jujilin snapshot after --name patch-omitted --cmd "./scripts/repro.sh"
jujilin validate --stage final
jujilin render --stage final
jujilin portal && jujilin open --portal
```

## Annotated `jujilin.yaml` Reference

```yaml
project:
  name: "orders-platform"
  description: "Large monolith + surrounding services"

strict_gate: false            # true = deny edits if no active run exists
enforce_planned_files: false  # true = lock approved edits strictly to files_to_modify

branding:                     # Strictly optional; omit for default neutral palette
  company_name: "Acme Systems"
  logo: "assets/logo.png"     # PNG, JPEG, WebP, GIF, or SVG (auto-extracts WCAG AA colors)
  favicon: "assets/favicon.ico"
  palette_mode: "auto"        # "auto" or "manual"
  # colors:
  #   primary: "#0f766e"
  #   accent: "#ea580c"

external_projects:
  - name: "shared-auth"
    path: "../shared-auth"
    role: "Token & session consumer"
    coupling: ["http:/api/session", "event:user.updated"]

databases:                    # Read-only introspection (never stores DSN/credentials!)
  - name: "prod_ro"
    engine: "postgres"        # sqlite | postgres | mysql | mssql | oracle
    dsn_env: "JUJILIN_DB_DSN" # Preferred over inline `dsn`
    schemas: ["public"]

modules:
  orders:
    paths: ["src/orders/**"]
    entities: ["orders", "discount_rate"]
    contracts: ["PATCH /api/v1/orders/:id"]
    external_projects:
      - name: "reporting-sync"
        path: "../reporting-sync"
        role: "Nightly replica sync"
        coupling: ["db:orders"]

verification:
  commands:
    - "cargo test"
    - "reporting-sync::pytest" # Run inside external repo with <repo>::<cmd>

git:                          # Managed via `jujilin git sync`
  mode: "local_only"          # "local_only" | "gitignore" | "tracked"
  gitignore: []               # Managed block inside .gitignore (untouched if empty)
  local_only:                 # Managed block inside .git/info/exclude (never committed)
    - ".jujilin/"
    - "jujilin.yaml"
    - ".agents/"
    - ".claude/"
    - "AGENTS.md"
    - "CLAUDE.md"
```

## HTML Verification Book (9 Chapters)

Self-contained offline single-file `.html` book with a collapsible left mdBook sidebar (`[` shortcut), **Book View / All Chapters** toggle, **PDF / Print** export, **Dark / Light Mode**, copy buttons on code blocks, persistent sign-off checklist, and optional logo branding:

1. **Overview & Problem** — KPI strip (Risk, External Repos, Edge Cases, Diff Footprint, Verification, Audit Verdict), Blocker/Ready banner, acceptance criteria.
2. **Workflow & Data Flow** — Offline inline SVG pipeline diagram + detailed step cards + optional Mermaid source.
3. **Diagnostic & Proof** — Root cause, reproduction proof, evidence excerpts.
4. **Cross-Project Impact** — Offline System Coupling SVG, filterable external-impact matrix, deterministic blast-radius hits, SQL/stored-procedure/contract findings, 1-hop/2-hop call-graph callers, and live database objects.
5. **Edge Cases & Invariants** — Filterable cards by status (`needs_human_check`, `mitigated`, `verified`, `out_of_scope`).
6. **Proposed Fix & Code Diffs** — File search filter, **Unified / Split Side-by-Side** toggle, Expand/Collapse All, real `git diff` pulled straight from Git.
7. **Verification Evidence** — Command exit codes, durations, `DIFF-VERIFIED` badges, and before/after characterization snapshots.
8. **Independent Audit** — Unbiased blind/handoff audit verdict, diff-SHA freshness check, anti-bias guards, findings table, missed repos/edge cases.
9. **Human Sign-Off** — Checklist persisted in `localStorage`, live `--note` input, and one-click copyable `jujilin approve` command.

## Caching Architecture

`jujilin` uses two layers of caching to stay fast and token-efficient on huge codebases:

1. **Local Incremental Cache (`.jujilin/cache/`):**
   - `file-defs.json`: caches parsed function/stored-procedure definitions keyed by `(mtime_secs, mtime_nanos, size)` so repeated scans skip unchanged files.
   - `db-<name>.json`: caches live DB introspection objects (never DSNs/credentials) with `--ttl <seconds>` (default `3600`; override with `--refresh`).
   - Manage with `jujilin cache status` and `jujilin cache clear`.
2. **Deterministic Output (LLM Prompt-Cache Friendly):**
   - Scan matches, SQL findings, contract findings, call-graph edges, and DB objects are sorted deterministically so generated briefs stay byte-for-byte stable—maximizing prompt-cache prefix hits across agent turns.

## Unbiased Handoff & Blind Audit

Verify a previous agent's work without confirmation bias:

```bash
# Start a fresh audit directly from an existing uncommitted/modified working tree
jujilin audit init --task pr-check --title "Review previous agent diff"

# Or strip bias from an existing run (withholds diagnostic, fix, impacts & edge cases)
jujilin audit brief --run ord-142     # alias: jujilin handoff --blind

# Record the fresh reviewer's verdict (bound to current diff SHA)
jujilin audit record --verdict PASS|CONCERNS|REJECT --reviewer fresh-agent \
  --summary "Independent judgment" \
  --finding "HIGH|edge-case|path:line|What is wrong|How to fix"

# Normal continuation handoff between agents
jujilin handoff
```

## Localization, Dark Theme & Model/Effort Delegation

- **Custom Project/Module Guidelines (`guidelines:`):** Define shorthand or detailed rules globally in `jujilin.yaml`, per module (`modules.<name>.guidelines`), or per external project (`external_projects[].guidelines`). They appear automatically in HTML Chapter 1 (`#project-guidelines`), Chapter 9's persistent sign-off checklist (`require_signoff: true`), Markdown briefs, and the TUI `Overview` tab.
- **Conversation language (`--lang` / `language:`):** HTML verification books, the archive portal, and Markdown briefs auto-detect the conversation language from `dossier.json`/`scope.json` (or honor `language: "es"|"en"|"pt"|"fr"|"de"` and `--lang <code>`). All internal tokens (`needs_human_check`, `stored_proc`, `write_update`, `pre-edit`, etc.) are converted to natural human-readable labels.
- **Dark theme (`--theme auto|dark|light` / `branding.theme`):** Reports and the portal automatically respect OS `prefers-color-scheme: dark` with zero white flash, set native `color-scheme`, and persist manual toggle choices in `localStorage`.
- **Model/effort delegation (`routing:`):** Every `jujilin brief`, `audit brief`, and `handoff` includes a **Recommended Model & Effort Delegation** section:
  - **Low model / Low effort** for tightly scoped subtasks with exact `file:line` context.
  - **High model / High effort** for open-ended / no-context bugfixes, root-cause discovery, large multi-repo scopes, and blind audits.

## Interactive TUI (Vim Mode)

Launch the live terminal control panel to monitor runs, hook gates, blast-radius scans, DB objects, verification status, and approve changes directly with Vim keybindings:

```bash
jujilin tui [--dir <path>]
```

The UI auto-refreshes every 1.5s while in `NORMAL` mode as your AI agent updates `.jujilin/` state.

| Key / Command | Action |
| :--- | :--- |
| `j` / `k`, `↑` / `↓` | Move run selection / scroll detail pane |
| `Ctrl+d` / `Ctrl+u`, `PgDn` / `PgUp` | Half-page jump |
| `gg` / `G` | Jump to top / bottom |
| `h` / `l`, `←` / `→`, `Tab` / `Shift+Tab` | Switch pane / cycle detail tabs |
| `1`–`7` | Jump directly to `Overview`, `Workflow`, `Impacts/DB`, `Edge Cases`, `Diff/Verify`, `Audit`, `Worktrees` |
| `w` / `[` / `]` | Jump to `7:Worktrees` / cycle directly to previous or next Git worktree |
| `t` / `T` (Worktrees tab) | Open selected worktree in a new tab / split pane in the same Windows Terminal (`wt -w 0`) or tmux session |
| `Enter` | Set active run (Runs pane) / open HTML book (Detail pane) |
| `/` | Live filter runs by ID, title, stage, or risk |
| `:` | Enter ex-command mode |
| `a` | Approve selected run (confirmation overlay) |
| `o` / `p` | Open HTML verification book / open multi-run archive portal |
| `s` / `v` / `b` | Run scan / run verify / generate blind audit brief |
| `?` / `r` / `q` | Toggle help overlay / reload state / quit |

Ex-commands: `:q`/`:quit`, `:use [id]`, `:approve [note]`, `:render [pre|final]`, `:open [pre|final|portal]`, `:portal`, `:scan`, `:verify`, `:audit`, `:ec-status <id> <status> [note]`, `:wt`, `:wt-create <task> [branch] [base]`, `:wt-use <t>`, `:wt-tab [t]`, `:wt-split [t]`, `:wt-clean <t> [--force]`, `:strict` (toggle `strict_gate`), `:lock` (toggle `enforce_planned_files`), `:r`/`:refresh`, `:h`/`:help`.

## Command Reference

| Command | Purpose |
| :--- | :--- |
| `jujilin update [--check] [--workspace-only] [--binary-only] [--force-docs]` | Non-destructively upgrade workspace hooks/skills/config and/or update the CLI binary (automatic background checks every 24h; opt out with `JUJILIN_NO_UPDATE_CHECK=1` or `updates.auto_check: false`) |
| `jujilin tui [--dir <path>]` | Launch the live interactive TUI control panel with Vim mode |
| `jujilin setup [--adapter antigravity\|claude\|all] [--local-only] [--force]` | Scaffold config, hooks, skill, and `AGENTS.md`/`CLAUDE.md` |
| `jujilin git sync \| status` | Apply or inspect `.gitignore` and local-only `.git/info/exclude` rules |
| `jujilin doctor` | Verify git, config, branding, external repo paths, DB CLIs, hooks, git policy |
| `jujilin init --task <id> --title "..." [--module ...] [--symbol ...] [--external-repo ...]` | Create a run and starter dossier |
| `jujilin scope add-repo \| add-symbol` | Expand run scope dynamically (invalidates prior approval hash) |
| `jujilin scan [--symbol ...] [--regex]` | Streaming two-pass multi-repo symbol, SQL/proc, contract & call-graph scan |
| `jujilin db inspect [--engine ...] [--dsn-env ...] [--ttl <s\|0>] [--refresh]` | Read-only live DB introspection (SQLite/Postgres/MySQL/MSSQL/Oracle) |
| `jujilin brief --all \| --repo <name>` | Generate bounded per-repo (and database) Markdown briefs |
| `jujilin snapshot before \| after \| diff --name <id> --cmd "<cmd>"` | Golden-master characterization snapshots (canonical JSON diff) |
| `jujilin record problem \| step \| diagnostic \| impact \| edge-case \| fix` | Atomically update `dossier.json` sections |
| `jujilin validate --stage pre-edit \| final` | Strict completeness check |
| `jujilin render --stage pre-edit \| final [--logo ...] [--favicon ...]` | Compile offline HTML verification book |
| `jujilin open [--run <id>] [--stage ...] [--portal]` | Open HTML book or archive portal in default browser |
| `jujilin approve [--run <id>] [--sha <hash>] [--by ...] [--note ...]` | Record hash-locked human approval |
| `jujilin verify [--cmd ...] [--smart]` | Run tests (supports `<repo>::<cmd>`, or `--smart` for touched-module `verify_commands`) and bind results to diff SHA |
| `jujilin audit init \| brief \| record` | Unbiased blind adversarial audit workflow |
| `jujilin handoff [--blind]` | Continuation handoff pack or blind audit brief |
| `jujilin portal [--out ...]` | Compile branded multi-run archive at `.jujilin/index.html` |
| `jujilin ci check [--base <ref>] [--require-approval] [--require-audit] [--pr-comment <path>]` | CI/PR enforcement gate + Markdown summary |
| `jujilin cache status \| clear` | Inspect or clear `.jujilin/cache/` |
| `jujilin self-install [--dir <path>]` | Install binary to user bin dir (`%LOCALAPPDATA%\jujilin\bin` on Windows) and update User PATH |
| `jujilin runs` / `use <id>` / `status` / `schema` | Multi-run management & JSON schema printout |
| `jujilin worktree create \| list \| clean --task <id>` | Manage isolated Git worktrees under `.jujilin/worktrees/<task>` |
| `jujilin gate pre-edit \| post-edit [--protocol auto\|json\|claude]` | Lifecycle hook gate handlers (exit `0` JSON for Antigravity, exit `2` + stderr for Claude Code) |

## Lifecycle Hook Gates

- **Antigravity (`.agents/hooks.json`):** `PreToolUse` (`edit_file|write_file|run_command`) → `jujilin gate pre-edit`; `Stop` → `jujilin gate post-edit`.
- **Claude Code (`.claude/settings.json`):** `PreToolUse` (`Edit|Write|Bash`) → `jujilin gate pre-edit`; `Stop` → `jujilin gate post-edit`.
- Always allows edits inside `.jujilin/`, pure `jujilin ...` commands, and read-only shell commands (`git status`, `rg`, `2>&1`, `>/dev/null`).
- Blocks source edits **and mutating shell commands** (`sed -i`, `>`, `>>`, `tee`, `rm`, `mv`, `cp`, `patch`, `git checkout/reset/apply`) until pre-edit validation passes, `01-pre-edit-review.html` is rendered for the current hash, and `approval.json` matches.
- Optional `enforce_planned_files: true` locks approved edits strictly to `dossier.proposed_fix.files_to_modify`.
- On `Stop`, prompts continuation if tracked changes exist without a passing, diff-matched `verification.json` (when `jujilin verify` was used) and a current `02-final-verification.html`.

## License

MIT
