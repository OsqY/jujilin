# TODO IMPROVEMENTS

> Last updated: 2026-12-31

Shipped in `v0.7.0`: Isolated Git worktree runs (`jujilin worktree`), Automated diff-risk / churn hotspot / budget gate (`budget:`), Smart module-targeted test execution (`jujilin verify --smart`), Native Claude Code `exit 2` + `stderr` hook protocol (`--protocol claude`), and TUI inline color-coded diffs + edge-case status toggling (`e` / `:ec-status`).

## Pending Changes

### 1. Optional `PostToolUse` Fast Lint/Typecheck Hook (`jujilin gate post-tool`)
- **Category:** Feature
- **Source:** https://claude.com/ (Claude Code hook lifecycle docs)
- **What:** Add an opt-in `PostToolUse` hook handler (`jujilin gate post-tool`) that runs fast per-file lint/typecheck commands configured under `verification.post_tool_commands` immediately after an agent edits a file.
- **Where:** `src/gate.rs`, `src/config.rs`, `src/setup.rs`, `src/cli.rs`
- **Why:** Catching syntax, type, or formatting regressions immediately after each edit saves agent turns and prevents cascading broken edits.
- **Risk:** Slow commands in `PostToolUse` degrade responsiveness; must enforce short timeouts and per-extension matchers.
- **Effort:** Medium

### 2. Interactive Localhost Sign-Off Server (`jujilin serve`)
- **Category:** Feature / UI-UX
- **Source:** Internal UX review of Chapter 9 (`#signoff`) copy-paste approval flow
- **What:** Add `jujilin serve [--port 0] [--open]` serving the live HTML verification book and archive portal over `127.0.0.1` with a one-click **Approve / Reject with Note** button backed by CSRF-protected POST endpoints and live SSE reload.
- **Where:** New `src/serve.rs`, `src/cli.rs`, `src/main.rs`, `src/renderer.rs`, `src/assets/report.js`
- **Why:** Eliminates manual copy-pasting of `jujilin approve` commands between the browser and terminal.
- **Risk:** Introduces a local HTTP listener; must bind strictly to loopback, use a random per-session token, and never expose files outside `.jujilin/`.
- **Effort:** High

### 3. Tree-sitter AST Call-Graph & Symbol Resolution
- **Category:** Refactor / Feature
- **Source:** Internal review of `src/callgraph.rs` regex extractors
- **What:** Optionally augment regex-based definition/call extractors in `src/callgraph.rs` with `tree-sitter` grammars (behind optional Cargo features) for accurate multi-line signatures, nested scopes, overloaded methods, and import/alias tracking.
- **Where:** `Cargo.toml`, `src/callgraph.rs`, `src/scanner.rs`
- **Why:** Regex call graphs miss aliased imports, closures, and complex generics in large monoliths.
- **Risk:** Increases compile time and binary size across Windows/macOS/Linux release builds.
- **Effort:** High

### 4. Modularize `src/main.rs` and `src/tui.rs` into Submodules
- **Category:** Refactor
- **Source:** Codebase inspection (`src/main.rs`, `src/tui.rs`, `src/renderer.rs` > 1,600 lines each)
- **What:** Split `src/main.rs` command handlers into `src/commands/{setup,runs,scan,render,audit,update}.rs`, and split `src/tui.rs` into `src/tui/{state,input,draw,actions}.rs`.
- **Where:** `src/main.rs`, `src/tui.rs`, `src/lib.rs`
- **Why:** Smaller modules reduce cognitive load and merge-conflict risk when extending CLI commands or TUI panes.
- **Risk:** Purely structural refactor, zero behavior change.
- **Effort:** Medium

### 5. Migrate Deprecated `serde_yaml` & Add `cargo audit` / `rustfmt` to CI
- **Category:** Dependency / CI
- **Source:** `Cargo.lock` (`serde_yaml v0.9.34+deprecated`) and `.github/workflows/ci.yml`
- **What:** Migrate from deprecated `serde_yaml` to a maintained YAML crate (e.g. `serde_yaml_ng`), and add `cargo fmt --check` and `cargo audit` steps to `.github/workflows/ci.yml`.
- **Where:** `Cargo.toml`, `src/config.rs`, `.github/workflows/ci.yml`
- **Why:** Keeps dependencies actively maintained and CI reproducible/secure.
- **Risk:** Subtle YAML edge-case differences (anchors, multiline strings, null coercion).
- **Effort:** Low
