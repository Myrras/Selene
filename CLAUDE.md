# CLAUDE.md — Selene

Guidance for AI agents (and humans) working in this repository.

<!-- rust-base:start -->
<!-- Synced from rust-base. Do not edit this block here; change it in rust-base. -->
## Shared CI and recipes (rust-base)

CI, release and installer builds come from
<https://github.com/Myrras/rust-base>. `.github/workflows/` holds thin
callers (`ci.yml`, `ci-windows.yml`, `pr-checks.yml`, `build.yml`,
`integration.yml`) of its
reusable workflows, pinned `@v2`. The callers and the shared config files
(`.gitattributes`, `.editorconfig`, `rust-toolchain.toml`, `.prettierrc.json`,
`.prettierignore`, `eslint.config.js`, `tsconfig*.json`,
`.github/dependabot.yml`) are synced from rust-base: **change them there**,
not here. Behaviour is documented in the rust-base README.

App-specific CI settings (runner, Windows test scope, extra recipe, release
title prefix, integration packages and env) live in `.github/rust-base.json`.
That file is owned by this repo.

Dependabot runs monthly with minor/patch grouped (Cargo and npm); PRs carry
`release:patch`. Majors of app-specific dependencies come as separate PRs. Shared-stack majors
(React, Tauri, Vite, ESLint, ...) are ignored here: rust-base decides them.

- **Required checks on `main`:** `ci / ci-ok`, `pr-checks / Changelog entry`,
  `pr-checks / Release label`. Don't require `ci / frontend`, `ci / rust`,
  `ci / windows` or any `ci-windows` check. The labels `release:patch`, `release:minor`, `release:major`,
  `no-release` and `windows` must exist.
- **Release labels:** every PR carries exactly one of `release:patch`,
  `release:minor` or `release:major`, enforced by `pr-checks.yml`. Use
  `no-release` for CI, config or docs-only PRs. Merging to `main` releases:
  the version is the latest `v*` tag bumped by the highest label across the PRs
  merged since. Never bump the version or create a tag by hand; `just version`
  is for emergencies only.
- **Changelog gate:** every PR adds an entry under `## [Unreleased]` in
  `CHANGELOG.md` (user-facing changes only, _Keep a Changelog_). `pr-checks.yml`
  fails unless the PR touches `CHANGELOG.md` and that section holds at least one
  `- ` entry. The heading must stay exactly `## [Unreleased]`. `no-release` PRs
  need no entry.
- **`packageManager`:** don't add one to `package.json`. The shared workflows
  set pnpm 10; a second version fails setup.
- **Shared recipes** (`dev`, `dev-signed`, `build`, `build-signed`,
  `install-signed`, `check`, `test-core`, `format`, `version`, `version-check`,
  `rust`, `frontend`, `ci`, `sweep`) come from `ci/common.just` in rust-base.
  The justfile imports it with `import? '~/.rust-base/ci/common.just'`; link
  your clone with `ln -s /path/to/rust-base ~/.rust-base`. Don't redefine those
  names (just rejects duplicates) and never add `set allow-duplicate-recipes`:
  change the shared recipe in rust-base instead. Recipes that CI calls
  (`test-integration`) must not depend on shared recipes: in CI the optional
  import resolves to nothing.

### When to add the `windows` label

Windows CI runs on pushes to `main`, where it gates the release, and on PRs
that carry the `windows` label: `ci-windows.yml` runs it when the label is
added and on every new commit while it is there. On a PR it is not a required
check, so wait for `ci-windows / windows` before merging. Add `windows` to a PR
when it:

- touches `cfg(windows)`, `cfg(unix)` or `target_os` code, or platform-specific modules
- changes file paths, path separators, drive letters or case sensitivity; process spawning, PTY or shell quoting; environment variables; WSL
- changes the Windows settings in `tauri.conf.json` (bundle, NSIS) or installer scripts
- adds or upgrades a dependency with platform-specific code (`tauri`, `windows-rs`, `portable-pty`, …) or bumps the Rust toolchain
- fixes a Windows bug

Skip it for frontend-only, docs-only and purely cross-platform logic changes. If unsure, add it: `main` runs Windows after the merge anyway, and a failure there blocks the release.
<!-- rust-base:end -->

## Windows-sensitive spots

Where Windows behaviour differs in this repo (see the `windows` label rules above):

- `src-tauri/src/main.rs` (`windows_subsystem`), `src-tauri/src/lib.rs` (`cfg(target_os = "macos")` menu and `Emitter` import: Windows/Linux have none)
- `src-tauri/tauri.windows.conf.json` (no decorations, NSIS-only bundle) and `src-tauri/tauri.conf.json` (`bundle`, icons); the custom title bar in `src/App.tsx`
- file-backed tabs and path handling: `src-tauri/src/commands/fs.rs` (`dunce` canonicalisation of `\\?\` paths, allowed roots), plus export/import paths in `commands/export.rs`, `commands/import.rs`, `commands/multi.rs`
- `keyring` backends (`windows-native` vs `apple-native` vs `sync-secret-service`) in `crates/selene-core/Cargo.toml`, `crates/selene-core/src/secret.rs` and `crates/selene-core/src/secrets/`
- SQLite file paths (`crates/selene-core/src/driver/sqlite/`) and file export/import (`crates/selene-core/src/export/`, `import/`)

The Windows job tests `-p selene-core` only (`windows-test-scope`); the Tauri shell is compiled and clippy-checked there, not tested.

## What Selene is

Selene is a modern, sleek, cross-platform **desktop SQL editor** (in the spirit of
Beekeeper Studio), built in **Rust + Tauri**. It targets **Microsoft SQL Server**
first but is architected so additional drivers (PostgreSQL/MySQL/SQLite via sqlx)
slot in later without rework. macOS-first; Windows/Linux kept in mind.

> Naming: the product and the repo are both **Selene** now (renamed from the
> original codename `SELECT`). Crates are `selene-*`; bundle id `com.selene.app`.
> Public on GitHub: https://github.com/Myrras/Selene.

## Boilerplate (shared skeleton)

Selene's shared skeleton — the Cargo workspace shape (a `*-core` crate with
zero Tauri dependency + a thin `src-tauri` IPC layer + a presentation-only
React frontend), the `justfile`, the shared CI (`rust-base`), the shared
config files, the design tokens, and the layering/IPC conventions — is
extracted into a standalone template:

- **Repo:** rust-base. It is the **upstream** source of
  truth for the skeleton; Selene carries its domain (SQL drivers, editor,
  results grid) on top.
- **Rule:** when a change here touches the **shared skeleton or conventions**
  (not Selene-specific domain code), also open a **PR against rust-base**
  so it stays current. App-specific code does not flow back.

## Status — v1.0

- ✅ **`selene-core`** data layer: driver abstraction, MSSQL driver (tiberius),
  value conversion, streaming execution, schema introspection (incl.
  `use_database`/`current_database`), OS-keychain secret storage, CSV/JSON/XLSX
  exporters, a streaming CSV importer (coerce/infer + bound-parameter insert /
  create-table via `RowSource` + `create_table`/`import_rows`), and a SQL safety
  guard. Zero Tauri dependency; ~70 unit tests on plain `cargo test`.
- ✅ **Tauri IPC layer** (`src-tauri`): **26 commands**, streaming result/export/
  import channels, a local **filesystem layer** (file-backed `.sql` tabs +
  workspace-folder browsing + a change watcher), app state, dialog + log plugins,
  locked-down CSP.
- ✅ **Frontend** (`src/`): the real UI — connection sidebar + connect dialog with
  an inline **password prompt**, lazy/virtualized schema tree with right-click
  **context menus**, a **workspace file tree** (open folders, browse/open `.sql`
  files) with two-way **filesystem sync** and an external-edit **conflict** modal,
  a multi-tab CodeMirror 6 editor (MSSQL dialect, Cmd/Ctrl+Enter run, **schema-aware
  autocomplete**, in-editor **find & replace**), a per-tab **database switcher**,
  virtualized results grid with multi-result-set sub-tabs + status bar, the guard
  confirm/block flow, CSV/JSON/XLSX **export** + CSV **import** mapping modal (both
  with progress toasts), and a **settings modal** (incl. connection import/export
  and settings backup/restore). Dark-theme-first with a light toggle (crossfaded
  via the View Transitions API); Zustand (UI/stream) + TanStack Query (cached
  reads); typed IPC wrappers over all 26 commands. A token-driven **motion system**
  animates the whole UI (modals, toasts, tabs, schema tree, results, status) with a
  global `prefers-reduced-motion` guard — see _Motion & animation_ below.
- ✅ Integration tests (testcontainers MSSQL): `crates/selene-core/tests/mssql_integration.rs`
  exercises the public driver API against a real SQL Server (connect/test_connection,
  typed scalar mapping, batched streaming + ordering, `max_rows` truncation, multiple
  result sets, cooperative cancellation, leading-`USE` + rollback handling,
  introspection, CSV export, and CSV import: new table, existing table with
  reordering/subset, atomic rollback, and skip-mode). All `#[ignore]`-d; run via
  `just test-integration` (Docker required). Frontend tests run on Vitest: unit
  tests for the pure pieces (CellValue formatting, IPC error narrowing,
  connection-name matching, settings store) plus component/integration tests in
  jsdom + React Testing Library (editor-store result reducers, the `runQuery`
  guard→stream orchestration with a mocked `Channel`, ConnectionDialog incl. the
  password-handling contract, the lazy SchemaTree, EditorSearch, CsvImportModal,
  and the guard/toast UI). Real Tauri WebDriver E2E is still deferred (to land with CI).

## Tech stack

| Concern                | Choice                                                     |
| ---------------------- | ---------------------------------------------------------- |
| Shell / UI             | Tauri 2 + React + TypeScript + Vite                        |
| MSSQL driver           | `tiberius` (Tokio, `tokio-util` compat, `rustls` TLS, on by default) |
| Future drivers         | `sqlx` (pg/mysql/sqlite) behind the same trait             |
| Credentials            | `keyring` (OS keychain)                                    |
| Export                 | `csv`, `serde_json`, `rust_xlsxwriter`                     |
| SQL editor             | CodeMirror 6 + `@codemirror/lang-sql` (MSSQL dialect)      |
| Results grid           | TanStack Table + `@tanstack/react-virtual` (MIT)\*         |
| FE state               | Zustand (UI/stream) + TanStack Query (cached reads)        |
| Motion                 | In-house CSS tokens + `usePresence` hook (no animation lib)\*\* |

\* **Grid: TanStack, not Glide.** Glide Data Grid 6.x peer-deps cap at React 18
(`^16.12.0 || 17.x || 18.x`) and this app is on React 19, so it does not
install/run cleanly. TanStack Table (column model) + `@tanstack/react-virtual`
(row/column windowing) are both MIT and React-19-safe, keep the bundle lean (no
canvas/lodash deps), and virtualize cleanly for large streamed result sets. The
body cells are read straight from the in-place-mutated row buffer rather than
from the table's row model (which memoizes on the `data` reference and would go
stale on append). Revisit Glide if/when it ships React 19 support.

\*\* **Motion: in-house, not Framer Motion.** Animation is CSS transitions +
keyframes driven by the `--dur-*` / `--ease-*` tokens, plus one ~40-line
`usePresence` hook (`src/lib/motion.ts`) for animating elements out before they
unmount. This adds **zero** bundle weight (vs ~50 kB+ for `motion`), matches the
existing CSS-Modules-+-tokens architecture, and stays React-19-safe. Reach for a
library only if a future feature genuinely needs layout/FLIP or shared-element
transitions that CSS can't express — and weigh the bundle cost first.

## Architecture

A Cargo **workspace**. `selene-core` holds all DB/query/export logic and has
**zero Tauri dependency** (so it's plain-`cargo test`-able and reusable by a
future CLI). `src-tauri` is a thin IPC/state adapter (plus a small `std::fs`
layer for file-backed tabs). `src/` is the React app.

```
Selene/
├─ Cargo.toml                  # [workspace]; [workspace.package] version is the source of truth
├─ justfile                    # drivers-check/test-integration; imports shared common.just (dev, build, check, format, version...)
├─ crates/selene-core/src/
│  ├─ value.rs                 # CellValue, Column, LogicalType, TemporalKind (driver-neutral)
│  ├─ connection_spec.rs       # ConnectionSpec, AuthMethod (open enum), DriverId, TlsConfig
│  ├─ capabilities.rs          # DriverCapabilities (UI feature gating)
│  ├─ error.rs                 # CoreError (redaction-safe)
│  ├─ secret.rs                # Secret (redacts Debug, zeroizes on drop)
│  ├─ driver/                  # DatabaseDriver/Connection/RowSink/RowSource traits + driver_for()
│  │  └─ mssql/                # tiberius impl: config, convert, stream, introspect, import, error
│  ├─ introspect.rs            # DatabaseInfo/SchemaInfo/TableInfo/ColumnInfo
│  ├─ export/                  # Exporter (RowSink) → csv/json/xlsx
│  ├─ import/                  # CsvRowSource (RowSource) + coerce/infer ← csv
│  ├─ guard/                   # SQL safety classifier (classify → GuardVerdict)
│  └─ secrets/                 # keyring wrapper (KeychainStore)
├─ src-tauri/src/
│  ├─ lib.rs                   # Tauri builder, plugins, AppState, command registration
│  ├─ state.rs                 # AppState: ConnectionStore + secret cache + sessions + running queries + fs watcher
│  ├─ error.rs                 # IpcError (serde) ← CoreError, sanitized
│  ├─ mcp/                     # in-app MCP server (rmcp HTTP): mod, results, query, claude
│  └─ commands/{connection,session,introspect,query,export,import,fs}.rs
└─ src/                        # React + Vite frontend (presentation only)
   ├─ components/              # UI (SqlEditor, ResultsGrid, SchemaTree, FileTree, *Modal, …)
   ├─ state/                   # Zustand stores (editor, session, settings, workspace, layout, theme, …)
   ├─ lib/                     # runQuery, fsSync, sqlCompletion, connect, motion, cellFormat, …
   └─ ipc/                     # typed command wrappers + channels + hand-written domain types
```

### Driver abstraction (the core contract)

`crates/selene-core/src/driver/mod.rs` defines `DatabaseDriver`, `Connection`,
`RowSink`, and `RowSource` (`#[async_trait]`). Dispatch is dynamic
(`Box<dyn Connection>`); Cargo **features** gate which drivers compile
(`default = ["mssql"]`). Adding a backend = new `driver/<name>/` module + a
feature + a `DriverId` variant + a registration arm in `driver_for()`. **No IPC
or frontend change needed.**

- Core `Connection` methods: `execute` (streams rows to a `RowSink`, honours a
  `CancelToken`), the four `list_*` introspection calls, and `ping`. Optional
  methods (default to `Unsupported`, implemented by MSSQL): `use_database`,
  `current_database`, `create_table`, and `import_rows` (pulls from a `RowSource`).
- `CellValue` is driver-neutral; **decimals are strings** (no precision loss);
  unknown types become `CellValue::Unsupported` (lossless).
- Cancellation: `CancelToken` is awaitable — drivers race every blocking await
  against it (`CancelToken::bound`), so a cancel interrupts even a query the
  server has not answered yet. After a mid-query cancel the Tauri layer
  replaces the session's connection (the closed socket makes the server abort
  the in-flight query); multi-target runs drop their transient connections.

### Tauri IPC contract

Commands return `Result<T, IpcError>` where `IpcError = { message, kind }`
(sanitized; never contains secrets). Tauri 2 maps camelCase JS argument keys to
the snake_case Rust parameters.

| Command                    | Args                                                                                       | Returns                                           |
| -------------------------- | ------------------------------------------------------------------------------------------ | ------------------------------------------------- |
| `connections_list`         | –                                                                                          | `ConnectionSpec[]`                                |
| `connection_save`          | `{ spec, password? }`                                                                      | `ConnectionSpec`                                  |
| `connection_delete`        | `{ id }`                                                                                    | –                                                 |
| `connection_reorder`       | `{ ids }`                                                                                   | –                                                 |
| `connection_test`          | `{ spec, password? }`                                                                       | `TestReport`                                      |
| `connections_import`       | `{ specs }`                                                                                 | `ConnectionSpec[]`                                |
| `session_connect`          | `{ connectionId, password? }`                                                               | `SessionInfo { sessionId, driver, capabilities }` |
| `session_disconnect`       | `{ sessionId }`                                                                             | –                                                 |
| `session_use_database`     | `{ sessionId, database }`                                                                   | –                                                 |
| `session_current_database` | `{ sessionId }`                                                                             | `string`                                          |
| `databases_list`           | `{ sessionId }`                                                                             | `DatabaseInfo[]`                                  |
| `schemas_list`             | `{ sessionId, database }`                                                                   | `SchemaInfo[]`                                    |
| `tables_list`              | `{ sessionId, database, schema }`                                                           | `TableInfo[]`                                     |
| `columns_list`             | `{ sessionId, database, schema, table }`                                                    | `ColumnInfo[]`                                    |
| `guard_check`              | `{ sql, readOnly }`                                                                         | `GuardVerdict`                                    |
| `query_run`                | `{ sessionId, sql, maxRows?, onEvent: Channel<QueryEvent> }`                                | `{ queryId }`                                     |
| `query_cancel`             | `{ queryId }`                                                                               | –                                                 |
| `export_result`            | `{ sessionId, sql, format, path, maxRows?, setIndex?, csvOptions?, onProgress: Channel<ExportEvent> }` | `ExportSummary`                                   |
| `import_csv_analyze`       | `{ path, options? }`                                                                        | `CsvAnalysis` (headers, sampleRows, inferred[])   |
| `import_csv`               | `{ sessionId, path, target, mapping, options, onProgress: Channel<ImportEvent> }`           | `ImportSummary`                                   |
| `file_read`                | `{ path }`                                                                                  | `string`                                          |
| `file_write`               | `{ path, content }`                                                                         | –                                                 |
| `dir_list`                 | `{ path }`                                                                                  | `FsEntry[]` (subdirs + `.sql` files)              |
| `canonicalize_path`        | `{ path }`                                                                                  | `string`                                          |
| `fs_watch`                 | `{ path }`                                                                                  | –                                                 |
| `fs_unwatch`               | `{ path }`                                                                                  | –                                                 |
| `mcp_configure`            | `{ enabled, port, maxRows, queryTimeoutSecs }`                                              | `McpStatus { running, port, error }`              |
| `mcp_status`               | –                                                                                           | `McpStatus { running, port, error }`              |
| `mcp_token_get`            | –                                                                                           | `string`                                          |
| `mcp_token_regenerate`     | –                                                                                           | `string`                                          |
| `mcp_install_claude`       | –                                                                                           | `string` (runs `claude mcp add`, user scope)      |
| `mcp_results_sync`         | `{ tabs }`                                                                                  | –                                                 |
| `mcp_rows_response`        | `{ requestId, rows?, error? }`                                                              | –                                                 |

**`query_run` streams over a `tauri::ipc::Channel<QueryEvent>`.** `QueryEvent` is
tagged by a `kind` field with **camelCase** fields:
`{kind:"started", queryId}` → (`{kind:"meta", setIndex, columns}`,
`{kind:"rows", setIndex, rows}`\*, `{kind:"setEnd", setIndex, affected}`)+ →
`{kind:"finished", outcome, elapsedMs}`, or terminal `{kind:"cancelled"}` /
`{kind:"failed", message}`. `ExportEvent`: `{kind:"progress", rows}`,
`{kind:"done", rows}`, `{kind:"failed", message}`. `ImportEvent`:
`{kind:"progress", rows}`, `{kind:"done", inserted, skipped}`,
`{kind:"failed", message}`.

**Filesystem layer** (`commands/fs.rs`) backs file-tabs and the workspace tree
with thin, canonicalized `std::fs` wrappers (no `selene-core` involvement):
`file_read`/`file_write` (atomic temp-then-rename), `dir_list` (immediate subdirs
+ `.sql` files, for the lazy tree), and `fs_watch`/`fs_unwatch`. Unlike the
streaming commands, the watcher emits a **global Tauri event** `"fs:change"` (not
a `Channel`): `{kind:"changed"|"removed", path}` (canonical paths). The frontend's
`startFileSync()` (`src/lib/fsSync.ts`) listens and reconciles open tabs (silent
reload when clean, conflict modal when the buffer is dirty, noop on our own write).
File contents are treated like SQL text — never logged above `DEBUG`/`TRACE`.

**CSV import** (`import_csv`) inserts via **multi-row bound-parameter** `INSERT`s
(never spliced cell values), sub-batched to stay under SQL Server's 2100-param
limit, and wraps everything (incl. an "import as new table" `CREATE TABLE`) in a
transaction when `options.atomic`. It is refused on a read-only connection. The
parse/coerce/infer logic is DB-agnostic in `selene-core/src/import/`
(`CsvRowSource` is a `RowSource` — the inverse of `export`'s `Exporter: RowSink`);
the write path is `Connection::{create_table, import_rows}`.
`import_csv`/`import_csv_analyze` arg sub-objects (`target`, `mapping`,
`options`) use **camelCase** fields (`csvIndex`, `targetColumn`, `sqlType`,
`hasHeader`, …); `ImportSummary { rows_inserted, rows_skipped }` stays snake_case.

> ⚠️ **Field-casing nuance for the frontend:** the IPC _envelope/event_ types use
> camelCase (`queryId`, `setIndex`, `elapsedMs`), but the embedded **core domain
> types keep snake_case** field names: `Column { name, ordinal, db_type, logical,
nullable }`, `CellValue` is adjacently tagged `{ "t": …, "v": … }`,
> `ConnectionSpec { …, read_only, … }`, `DatabaseInfo { name, is_system }`,
> `ColumnInfo { …, data_type, is_primary_key, max_length }`, etc. Match these
> exactly in hand-written TS types. (ts-rs auto-generation is deferred to a later
> phase — see Roadmap.)

`query_run` enforces the SQL guard server-side: a `Block` verdict (e.g. a
non-SELECT on a read-only connection) is refused before execution.

### MCP server

- **Endpoint:** rmcp Streamable HTTP on `127.0.0.1:<port>/mcp` (loopback only).
  Every request needs `Authorization: Bearer <token>`; the token lives in the
  OS keychain. Off by default (`mcp_configure`).
- **Tools:** `list_results`, `get_result` (tabs on connections with
  `mcp.read_results`), `list_connections`, `run_query` (timeout: `queryTimeoutSecs`, clamped 5-3600 s, default 120).
- **Paging:** `get_result` and `get_query_rows` (rows of a `run_query` result)
  take `offset` (default 0), `limit` (default max rows) and `all` (every row
  from `offset`; can be a very large payload). Each set returns `offset`,
  `rows`, `totalRows`, `hasMore` and `nextOffset` (null when done).
- **Access:** per connection via `ConnectionSpec.mcp` (`McpAccess { read_results,
  run_queries, allow_writes }`). Re-read from the store and re-checked on every call.
- **Guard:** read-only mode refuses any non-`Info` verdict; write mode
  (`allow_writes` on a non-read-only connection) refuses only `Block`. Runs use
  their own transient connection.
- **Frontend:** pushes debounced tab snapshots via `mcp_results_sync`. Each
  `run_query` emits `mcp:query`, which drives the toast. A `get_result` window
  past the snapshot emits `mcp:rows-request { requestId, tabId, setIndex,
  offset, limit|null }`; the frontend answers with `mcp_rows_response` from the
  tab's current run (10 s timeout).

## Build, run, test

Prefer `just` (run `just` to list recipes). The Tauri CLI is provided by the
local `@tauri-apps/cli` dev-dependency, so use `pnpm tauri …` (no global install).

Most recipes (`dev`, `dev-signed`, `build`, `build-signed`, `install-signed`,
`check`, `test-core`, `format`, `version`, `version-check`, `ci`, `rust`,
`frontend`, `sweep`) are shared: see "Shared CI and recipes" above. The justfile
only defines `drivers-check` and `test-integration`.

```
just dev            # shared: run the app (Vite + Tauri, hot reload)
just build          # shared: production bundle (.app + APFS .dmg)
just install-signed # shared: signed release build, installed to /Applications
just ci             # shared: the full CI pipeline locally (rust, then frontend)
just check          # shared: cargo check --workspace
just test-core      # shared: selene-core unit tests
just drivers-check  # clippy + tests for the sqlite/postgres/mysql/mongodb features
just test-integration  # dockerized MSSQL/PostgreSQL/MySQL/MongoDB tests (Docker required)
just format         # shared: rustfmt + prettier (writes)
just version 1.1.0  # shared: bump + sync version across all manifests (emergencies only; CI bumps on merge)
just version-check  # shared: verify versions are in sync
```

Every recipe exports `CARGO_TARGET_DIR` pointing at the **main checkout's**
`target/`, so git worktrees share one build cache instead of each starting
cold. Cargo locks that directory: two builds in different worktrees serialise
rather than run in parallel. Release builds use cargo's default codegen
settings — fat LTO + `codegen-units = 1` made the final link ~110s slower on
every build for ~3.5 MB of binary size.

### Local MSSQL for development

The app binds **no ports** (it's a client) — point it at any host:port. For tests
and manual checks, do **not** assume port 1433 is free:

- Integration tests use **testcontainers** → ephemeral host ports, no conflict.
- For a throwaway server, map a non-default port, e.g.
  `docker run -d --name selene-mssql-dev -e ACCEPT_EULA=Y -e MSSQL_SA_PASSWORD=<fictitious-strong-pw> -p 14333:1433 mcr.microsoft.com/mssql/server`,
  then connect to `localhost:14333`.

### macOS keychain prompt during development

`just dev` ad-hoc-signs the binary, and that signature changes on every rebuild,
so macOS treats each run as a new app and re-shows the _"Selene wants to use your
confidential information stored in com.selene.app"_ keychain prompt — "Always
Allow" can't stick because there's no stable signing identity to remember. This
is a **dev-only artifact**: a signed/notarized release (see Roadmap) reads its
own keychain items silently, so end users never see it.

- **`just dev-signed`** builds and launches a debug `.app` signed with a _stable_
  self-signed certificate (default name `Selene Dev`, set in
  `src-tauri/tauri.dev-signed.conf.json`, applied only via that recipe's
  `--config` so normal `tauri build` is unaffected). Because the signing identity
  is constant across rebuilds, a single "Always Allow" persists. One-time setup:
  create a self-signed _Code Signing_ certificate named `Selene Dev` via Keychain
  Access → Certificate Assistant → Create a Certificate. Tradeoff: it runs a
  bundle, so there's **no hot reload** — keep `just dev` for fast iteration.
- Within a single run, only the **first** connect (or test) of a connection reads
  the keychain; the password is then cached in-process
  (`AppState::secret_cache`), so reconnecting it neither re-reads the keychain nor
  re-prompts. The cache is updated on `connection_save` and cleared on
  `connection_delete` (see `state.rs`).

## Conventions

- **Rust:** `#![forbid(unsafe_code)]` in every crate; `cargo clippy -- -D warnings`
  must pass; `cargo fmt`. Idiomatic, comment the _why_ of non-obvious logic.
- **Motion & animation (always-on):** Selene should feel fluid, not static.
  Every new UI surface ships _with_ motion as part of the work — it is not
  optional polish to add "later". Treat a feature with no transitions the way
  you'd treat one with no styling.
  - **Use the tokens, never raw values.** Timing comes from `--dur-1..4` and the
    `--ease-*` curves in `src/styles/tokens.css`. Don't hard-code `0.2s ease` in
    a component. If you need a new curve/duration, add a token.
  - **Animate out, not just in.** Anything that mounts/unmounts (modals, toasts,
    menus, popovers) must animate _both_ directions. Use the `usePresence` hook
    in `src/lib/motion.ts`: it keeps the node mounted across its exit, and you
    drive the CSS with `data-state="open" | "closed"` (see `Modal`, `Toasts`).
  - **State, hover, and focus transition** — don't snap. Add `transition` on the
    specific properties that change (background, color, border, transform). The
    base `button`/`input` styles already do this; match that bar.
  - **Performance: animate only `transform` and `opacity`** (GPU-cheap). Never
    transition layout properties (width/height/top/left/margin) in hot paths, and
    **never** add a per-row mount animation in the virtualized results grid — it
    replays on every scroll recycle. Animate the _container_ once instead (see
    `ResultsGrid` `.scroll`). The theme crossfade (colour) is the one sanctioned
    exception and is handled via the View Transitions API in `themeStore`.
  - **Respect reduced motion.** A global `@media (prefers-reduced-motion: reduce)`
    guard in `global.css` neutralizes CSS animation/transition durations; any
    JS-driven timing (exit delays) must honour `prefersReducedMotion()` the way
    `usePresence` and the toast store do. Motion must never be the _only_ carrier
    of meaning. Keep `--dur-*` (CSS) and `MOTION` (JS, ms) in sync.
  - **Taste:** subtle and quick (~90–360 ms). `ease-out` for entrances, `ease-in`
    for exits, `ease-spring` sparingly for "pops". This is a precision tool — read
    as responsive, not showy.
- **Security (always-on):**
  - Passwords/tokens live **only** in the OS keychain via `keyring`; never on disk,
    never in logs. Use the `Secret` newtype (redacted `Debug`, zeroized on drop).
  - **Never log** SQL text, file contents, or row/cell data above `DEBUG`/`TRACE`,
    and never log secrets. IPC errors are sanitized in `src-tauri/src/error.rs`.
  - TLS is on by default; `trust_server_certificate` is an explicit per-connection
    opt-in. SQL identifiers spliced into introspection are bracket-quoted; all
    other user values are bound parameters.
  - tiberius uses the **`rustls`** TLS backend (not `native-tls`): on macOS
    (`aarch64-apple-darwin`) the native-tls/Secure Transport backend fails the TLS
    handshake against SQL Server's self-signed certificate (`connection closed via
    error`), which breaks the macOS-first desktop target. `rustls` connects across
    macOS/Windows/Linux and is exercised by `crates/selene-core/tests/mssql_integration.rs`.
    Do not switch back to native-tls without re-validating on macOS.
  - The SQL guard + per-connection read-only mode are defence-in-depth, not a
    substitute for least-privilege DB logins.
  - In tests/fixtures use **only fictitious** sample data — no real credentials,
    customer data, or personal data.
- **Settings discoverability (always-on):** When implementing any new feature
  that introduces user-visible behaviour — defaults, formatting, toggles,
  thresholds, density, shortcuts — ALWAYS ask the user (via `ask-user`)
  whether the feature should be exposed in `SettingsModal` before finishing.
  If yes, add the field to `src/state/settingsStore.ts` (with a sensible
  default in `DEFAULTS`), wire it into the feature's read site via a
  `useSettingsStore` selector, and add a control to the appropriate section
  of `SettingsModal`. The store is localStorage-backed and deep-merges over
  `DEFAULTS` on load, so adding a new field never breaks existing users. If
  no, briefly note why in the PR/commit message (e.g. "fixed behaviour, not
  a preference"). Do not silently add hardcoded constants that a user might
  reasonably want to change.

## Git workflow

The repo is on GitHub (`Myrras/Selene`); use the **`gh` CLI** for PRs.
**Every code change goes through a branch → PR** — do not commit straight to
`main`. `main` stays releasable; every merged PR is released automatically
(see _Versioning_). We do **not** open a GitHub issue per change: the PR
is the unit of work (title + body capture the what and why). Conversations that
touch no code (questions, exploration) need no branch.

1. **Branch** — from an up-to-date `main`, named `short-description`
   (e.g. `multi-target-preview`). No issue-number prefix.
2. **Implement, commit, push** the branch. Commit subjects are free-form,
   imperative (Keep-a-Changelog voice). Per the global rule, **never add a
   `Co-Authored-By` trailer** (a `commit-msg` hook also strips Anthropic ones).
3. **PR** — `gh pr create --base main --fill` (or with an explicit title/body).
   The body carries the context an issue used to; no `Closes #…` needed. The
   PR must add its entry under `## [Unreleased]` in `CHANGELOG.md` (the
   `pr-checks / Changelog entry` check fails without one). Add the `windows`
   label when the change is Windows-sensitive (see _CI_ under _Versioning_).
4. **Merge = release** — merging a PR to `main` is the release; nobody bumps
   the version or tags by hand. Every PR needs exactly one of the labels
   `release:patch`, `release:minor` or `release:major`
   (`gh pr edit N --add-label release:minor`), enforced by the `Release label`
   check. CI, config or docs-only PRs get `no-release` instead.
   Get explicit user confirmation first, because merging publishes a release.

## Versioning

- **SemVer.** The `[workspace.package]` version in the root `Cargo.toml` is the
  single source of truth; `sync-version.sh` (shared) propagates it to
  `tauri.conf.json` and `package.json` (run `just version-check` to detect drift).
- **`CHANGELOG.md`** follows _Keep a Changelog_ and lists **only functional
  (user-facing) changes**. The shared gate (see above) applies.
- **CI:** thin callers of rust-base (see above). Selene's inputs live in
  `.github/rust-base.json`:
  - `ci`: `windows-test-scope: -p selene-core` and `extra-recipe:
    drivers-check` (clippy + tests for the sqlite/postgres/mysql/mongodb
    features). `release`: `title-prefix: Selene`, `require-deploy-key: true`.
  - `integration`: nightly + manual `just test-integration` (MSSQL,
    PostgreSQL, MySQL, MongoDB via testcontainers; `apt-packages: libdbus-1-dev
    pkg-config` for keyring). The keychain test stays excluded.
  - `build.yml`: dispatch only; the release dispatches it with `--ref <tag>`
    and the installers (macOS `.dmg`, Windows NSIS `.exe`) are attached to that
    tag's GitHub Release. A hand-pushed tag builds with
    `gh workflow run build.yml --ref vX.Y.Z`. Must stay named `build.yml`.
- **Releasing is automatic: every merge to `main` is a release** (rust-base
  release workflow, after `ci / ci-ok`, so Windows has passed). The version is the
  latest `v*` tag bumped by the highest `release:patch`/`release:minor`/`release:major` label across the
  PRs merged since that tag; `## [Unreleased]` becomes `## [X.Y.Z] - date`, the
  manifests and `Cargo.lock` are synced, `Release vX.Y.Z [skip ci]` is pushed to
  `main` with the annotated tag, the GitHub Release is created with the section
  as notes and `build.yml` is dispatched on the tag. An empty `## [Unreleased]`
  means already released.
  - **Release push = deploy key.** `main`'s ruleset can only be bypassed by the
    admin role and `DeployKey` (GitHub refuses the Actions app as a bypass actor
    on a user-owned repo), so the push goes over SSH with the write-enabled
    deploy key in secret `RELEASE_DEPLOY_KEY`, passed explicitly to the release
    job. Without it the job fails with the setup commands. Rotating = new deploy
    key + `gh secret set RELEASE_DEPLOY_KEY`, then delete the old key.

- **Not yet set up:** Conventional Commits, pre-commit hooks,
  signed/notarized releases, and auto-update.

## Roadmap (high level)

Shipped through **v1.0**: MSSQL connect/auth + keychain, streaming query run +
cancel, schema tree, CSV/JSON/XLSX export, CSV import, SQL guard + read-only mode,
file-backed `.sql` tabs + workspace tree + filesystem sync, schema-aware
autocomplete, find & replace, per-tab database switcher, settings (+ backup/restore).

Beyond v1.0: Windows/Linux packaging • sqlx drivers (pg/mysql/sqlite) + ts-rs type
generation • transactions + query plans • in-grid data editing • SSH tunnel +
Windows/Entra auth • signed/notarized releases + auto-update + CI.
