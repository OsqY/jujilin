# jujilin

A general-purpose, stack-agnostic **verification and change-control harness** built in Rust for large monoliths, multi-monolith systems, and microservice fleets.

`jujilin` enforces a strict pre-edit investigation workflow, tracks intervening **external repositories**, runs deterministic multi-repo blast-radius + SQL/stored-procedure/contract + 1-hop/2-hop call-graph scans, introspects **live databases** (read-only), generates isolated per-repo subagent briefs, captures golden-master snapshots, hardens AI agent edits (including mutating shell commands), and compiles **self-contained offline HTML verification books** (mdBook-style collapsible left sidebar)—optionally branded with your company logo, favicon, and automatically extracted WCAG-safe colors.

## Install

```bash
cargo install --path .
```

Or build from source:

```bash
cargo build --release
```

## Quick Start

```bash
# Scaffold config, hooks (file + shell gates), verification skill, and AGENTS.md
# Use --adapter antigravity (default), claude, or all
# Use --local-only to hide jujilin files in .git/info/exclude (never touches .gitignore or commits)
jujilin setup --dir /path/to/your-project --adapter all --local-only

# Sync/inspect .gitignore vs local-only .git/info/exclude rules from jujilin.yaml
jujilin git sync
jujilin git status

# Check git, config, branding, external repo paths, DB CLIs, and hook wiring
jujilin doctor

# Initialize a run (including any ad-hoc external repos that intervene)
jujilin init \
  --task ord-142 \
  --title "Fix omitted fields overwriting defaults" \
  --module orders \
  --symbol discount_rate \
  --external-repo notifier=../notifier-service

# Deterministic scan: symbols + multi-line SQL/stored procs/triggers/EXEC/MERGE
# + OpenAPI/proto/GraphQL/routes/events + 1-hop/2-hop call-graph callers
jujilin scan

# Optional: read-only live database introspection (never stores DSN/credentials!)
jujilin db inspect --engine postgres --dsn-env JUJILIN_DB_DSN --name prod_ro
# Supported engines: sqlite | postgres | mysql | mssql | oracle

# Add another intervening external repo or symbol mid-run (invalidates prior approval hash)
jujilin scope add-repo reporting=../reporting-sync --coupling "db:orders"
jujilin scope add-symbol OrderPatchDto

# Generate bounded Markdown investigation briefs for isolated per-repo subagents
# (also generates briefs/database.md when db-objects.json is present)
jujilin brief --all

# Capture baseline characterization output before changing code
jujilin snapshot before --name patch-omitted --cmd "./scripts/repro.sh"

# Build & populate dossier.json atomically (safe for agents & subagents)
jujilin record problem --description "..." --risk HIGH
jujilin record step --layer http --component OrderController --location src/orders.rs:42
jujilin record diagnostic --root-cause "..." --proof "..."
jujilin record impact --project notifier --risk LOW --analysis "..."
jujilin record edge-case --id EC-01 --title "..." --scenario "..." --mitigation "..."
jujilin record fix --strategy "..." --file src/orders.rs

# Validate & render the pre-edit HTML book, then open it in your browser
jujilin validate --stage pre-edit
jujilin render --stage pre-edit
jujilin open --stage pre-edit

# After human review, approve using the SHA printed in the HTML
jujilin approve --run ord-142 --sha <sha>

# After editing: run deterministic verification (binds results to git diff SHA)
jujilin verify --cmd "cargo test" --cmd "notifier::npm test"
jujilin snapshot after --name patch-omitted --cmd "./scripts/repro.sh"

# Validate & render the final HTML verification book + multi-run archive portal
jujilin validate --stage final
jujilin render --stage final
jujilin portal
jujilin open --portal

# CI / PR gate (emits Markdown summary comment)
jujilin ci check --base origin/main --require-approval --require-audit --pr-comment pr-comment.md

# Unbiased handoff & blind adversarial audit of another agent's work
jujilin audit init --task pr-check --title "Review previous agent diff"
jujilin audit brief --run ord-142            # strips prior agent rationalizations
jujilin audit record --verdict PASS --summary "Verified cleanly" --reviewer fresh-agent
jujilin handoff --blind                      # emit anti-bias transfer brief (or omit --blind for continuation)
```

## Multi-Run & Diagnostics

```bash
jujilin runs          # List all runs with stage, risk, approval, and ext repo count
jujilin use <task-id> # Switch active run
jujilin status        # Inspect active run details and hashes
jujilin doctor        # Check git, jujilin.yaml, branding, external repo paths, DB CLIs, hooks
jujilin schema        # Print the machine-readable dossier.json contract/template
jujilin portal        # Build branded multi-run archive at .jujilin/index.html
jujilin open          # Open current HTML book (or --portal) in default browser
```

## Optional HTML Branding

Branding is completely optional. Without a `branding:` section, books use a clean neutral theme with light/dark mode support. To brand reports automatically:

```yaml
branding:
  company_name: "Acme Systems"
  logo: "assets/logo.png"        # PNG, JPEG, WebP, GIF, or SVG
  favicon: "assets/favicon.ico"  # Optional; defaults to logo if omitted
  palette_mode: "auto"           # Extracts WCAG AA-safe colors from your logo
  # colors:                      # Optional manual overrides
  #   primary: "#0f766e"
  #   accent: "#ea580c"
```

You can also pass `--logo path/to/logo.png --favicon path/to/favicon.ico` directly to `jujilin render` or `jujilin portal`.

## Lifecycle Hook Gates

- **Antigravity (`.agents/hooks.json`):** `PreToolUse` (`edit_file|write_file|run_command`) → `jujilin gate pre-edit`; `Stop` → `jujilin gate post-edit`.
- **Claude Code (`--adapter claude` or `--adapter all`, `.claude/settings.json`):** `PreToolUse` (`Edit|Write|Bash`) → `jujilin gate pre-edit`; `Stop` → `jujilin gate post-edit`.
- Always allows edits inside `.jujilin/`, pure `jujilin ...` commands, and read-only shell commands (`git status`, `rg`, `2>&1`, `>/dev/null`).
- Blocks source edits **and mutating shell commands** (`sed -i`, `>`, `>>`, `tee`, `rm`, `mv`, `cp`, `patch`, `git checkout/reset/apply`) until pre-edit validation passes, `01-pre-edit-review.html` is rendered for the current hash, and `approval.json` matches.
- Optional `enforce_planned_files: true` in `jujilin.yaml` locks approved edits strictly to `dossier.proposed_fix.files_to_modify` (preventing scope creep).
- On `Stop`, prompts continuation if tracked changes exist without a passing, diff-matched `verification.json` (when `jujilin verify` was used) and a current `02-final-verification.html`.

## License

MIT (or update to your preferred license before external distribution).
