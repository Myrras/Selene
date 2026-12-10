//! MCP tools that list connections and run queries on them.
//!
//! Access is per connection (`spec.mcp`), re-read from the store on every call.
//! Writes need `allow_writes` and a connection that is not read-only; otherwise
//! the guard only lets plainly read-only batches through. Every run uses its
//! own transient connection, never a UI tab's session, and emits `mcp:query`
//! so the user sees what the agent did. SQL text and rows are never logged.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::service::RequestContext;
use rmcp::{schemars, tool, tool_router, RoleServer};
use selene_core::export::cell_to_json;
use selene_core::{
    classify_for, driver_for, CancelToken, CellValue, Column, ConnectionSpec, CoreError, DriverId,
    ExecOptions, ExecOutcome, Flow, GuardLevel, McpAccess, RowSink,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{Emitter, Manager};
use tokio_util::sync::CancellationToken;

use super::{McpState, SeleneMcp};
use crate::error::IpcError;
use crate::state::AppState;

const NO_ACCESS_AT_ALL: &str = "No connection gives MCP access. In Selene, edit a connection and enable 'Let MCP read results' and/or 'Let MCP run queries' under MCP access.";

fn not_found_msg(x: &str) -> String {
    format!("No connection named or with id '{x}'. Call list_connections for the ones MCP may use.")
}

fn denied_msg(name: &str) -> String {
    format!("Connection '{name}' does not allow MCP to run queries. Enable 'Let MCP run queries' in its connection dialog.")
}

fn reasons_text(reasons: &[String], fallback: &str) -> String {
    if reasons.is_empty() {
        fallback.to_string()
    } else {
        reasons.join("; ")
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct RunQueryArgs {
    /// Connection id or exact connection name (see `list_connections`).
    pub connection: String,
    /// The SQL batch to run.
    pub sql: String,
    /// Database to switch to before running, if any.
    #[serde(default)]
    pub database: Option<String>,
    /// Rows per result set in the first page (default: the configured max rows).
    #[serde(default)]
    pub limit: Option<usize>,
    /// Return every row of every set. Can be a very large payload.
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
pub struct GetQueryRowsArgs {
    /// `resultId` returned by `run_query`.
    pub result_id: String,
    /// Result set to page; omit for all sets.
    #[serde(default)]
    pub set_index: Option<usize>,
    /// First row to return (default 0).
    #[serde(default)]
    pub offset: Option<usize>,
    /// Rows to return (default: the configured max rows).
    #[serde(default)]
    pub limit: Option<usize>,
    /// Return every row from `offset`. Can be a very large payload.
    #[serde(default)]
    pub all: bool,
}

/// What the agent may do on one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Denied,
    ReadOnly,
    ReadWrite,
}

fn access(mcp: &McpAccess, read_only: bool) -> Access {
    if !mcp.run_queries {
        Access::Denied
    } else if mcp.allow_writes && !read_only {
        Access::ReadWrite
    } else {
        Access::ReadOnly
    }
}

/// Run the SQL guard for `access`; `Err` carries the reason for the agent.
/// Read-only refuses anything above `Info`; read-write allows `Confirm` (the
/// user opted in to writes) and refuses only `Block`.
fn check_guard(
    driver: DriverId,
    sql: &str,
    access: Access,
    name: &str,
    spec_read_only: bool,
) -> Result<(), String> {
    let verdict = classify_for(driver, sql, access != Access::ReadWrite);
    let refused = match access {
        Access::ReadWrite => verdict.level == GuardLevel::Block,
        _ => verdict.level != GuardLevel::Info,
    };
    if !refused {
        return Ok(());
    }
    let reason = reasons_text(&verdict.reasons, "statement is not a plain read");
    Err(if access == Access::ReadWrite {
        format!("Blocked by Selene's SQL guard: {reason}.")
    } else {
        let hint = if spec_read_only {
            " The connection itself is read-only."
        } else {
            " Enable 'Allow write queries' in its connection dialog to permit this."
        };
        format!("Connection '{name}' only allows read queries for MCP: {reason}.{hint}")
    })
}

/// One result set as collected (all rows the driver streamed).
#[derive(Debug, Default)]
struct SetOut {
    set_index: usize,
    columns: Vec<Value>,
    rows: Vec<Vec<Value>>,
    total_rows: u64,
    truncated: bool,
    affected: Option<u64>,
}

/// Window `[start, end)` of a page plus `hasMore`/`nextOffset`.
fn page_bounds(
    total: usize,
    offset: usize,
    limit: usize,
    all: bool,
) -> (usize, usize, Option<usize>) {
    let start = offset.min(total);
    let end = if all {
        total
    } else {
        start.saturating_add(limit).min(total)
    };
    (start, end, (end < total).then_some(end))
}

/// One page of a set in the shared paging shape.
fn page_json(set: &SetOut, offset: usize, limit: usize, all: bool) -> Value {
    let (start, end, next) = page_bounds(set.rows.len(), offset, limit, all);
    json!({
        "setIndex": set.set_index,
        "columns": set.columns,
        "offset": start,
        "rows": &set.rows[start..end],
        "totalRows": set.total_rows,
        "hasMore": next.is_some(),
        "nextOffset": next,
        "truncated": set.truncated,
        "affected": set.affected,
    })
}

const CACHE_SIZE: usize = 10;

/// A finished run kept for `get_query_rows`.
struct CachedResult {
    id: String,
    connection_id: String,
    connection_name: String,
    database: Option<String>,
    /// Unix ms; kept for diagnostics.
    #[allow(dead_code)]
    at: u64,
    sets: Vec<SetOut>,
}

static CACHE: LazyLock<Mutex<VecDeque<Arc<CachedResult>>>> = LazyLock::new(Default::default);

/// Push `entry`, evicting the oldest beyond `CACHE_SIZE`.
fn cache_push(cache: &mut VecDeque<Arc<CachedResult>>, entry: Arc<CachedResult>) {
    cache.push_back(entry);
    while cache.len() > CACHE_SIZE {
        cache.pop_front();
    }
}

fn no_cached_msg(id: &str) -> String {
    format!("No cached query result '{id}' (only the last {CACHE_SIZE} run_query results are kept). Run the query again.")
}

/// Access re-check for `get_query_rows`: the connection must still exist and
/// still allow MCP queries. `Err` is the same message `run_query` gives.
fn recheck(spec: Option<&ConnectionSpec>, cached_name: &str) -> Result<(), String> {
    match spec {
        None => Err(not_found_msg(cached_name)),
        Some(s) if access(&s.mcp, s.read_only) == Access::Denied => Err(denied_msg(&s.name)),
        Some(_) => Ok(()),
    }
}

/// Collects every streamed row as plain JSON, counting them per set.
struct CollectSink {
    sets: Vec<SetOut>,
}

impl CollectSink {
    fn new() -> Self {
        Self { sets: Vec::new() }
    }

    fn set(&mut self, set_index: usize) -> &mut SetOut {
        match self.sets.iter().position(|s| s.set_index == set_index) {
            Some(i) => &mut self.sets[i],
            None => {
                self.sets.push(SetOut {
                    set_index,
                    ..SetOut::default()
                });
                self.sets.last_mut().expect("just pushed")
            }
        }
    }

    fn total_rows(&self) -> u64 {
        self.sets.iter().map(|s| s.total_rows).sum()
    }
}

#[async_trait]
impl RowSink for CollectSink {
    async fn on_meta(&mut self, set_index: usize, columns: Vec<Column>) -> Flow {
        self.set(set_index).columns = columns
            .iter()
            .map(|c| json!({ "name": c.name, "type": c.db_type }))
            .collect();
        Flow::Continue
    }

    async fn on_rows(&mut self, set_index: usize, rows: Vec<Vec<CellValue>>) -> Flow {
        let set = self.set(set_index);
        for row in rows {
            set.total_rows += 1;
            set.rows.push(row.iter().map(cell_to_json).collect());
        }
        Flow::Continue
    }

    async fn on_set_end(&mut self, set_index: usize, affected: Option<u64>) -> Flow {
        // A later `None` must not erase a count already reported for the set.
        let set = self.set(set_index);
        set.affected = affected.or(set.affected);
        Flow::Continue
    }
}

/// Payload of the `mcp:query` event. Never carries SQL text or rows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct QueryEventPayload {
    connection_name: String,
    outcome: &'static str,
    rows: u64,
    elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn core_msg(e: CoreError) -> String {
    IpcError::from(e).message
}

fn tool_error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

/// Why a limited run stopped early.
#[derive(Debug, PartialEq, Eq)]
enum Stop {
    Cancelled,
    TimedOut,
}

/// Drive `fut` until it ends, the request is cancelled or `limit` elapses. On
/// an early stop `cancel` is tripped and `fut` is dropped, which drops the
/// transient connection it owns.
async fn with_limits<T>(
    fut: impl Future<Output = T>,
    ct: &CancellationToken,
    limit: Duration,
    cancel: &CancelToken,
) -> Result<T, Stop> {
    let stop = tokio::select! {
        out = fut => return Ok(out),
        _ = ct.cancelled() => Stop::Cancelled,
        _ = tokio::time::sleep(limit) => Stop::TimedOut,
    };
    cancel.cancel();
    Err(stop)
}

/// Run `sql` on a transient connection, dropped on every path. Returns the
/// outcome and the database the batch ended in (when the driver reports one).
async fn execute(
    state: &AppState,
    spec: &ConnectionSpec,
    database: Option<&str>,
    sql: &str,
    sink: &mut CollectSink,
    ct: &CancellationToken,
    limit: Duration,
) -> Result<(ExecOutcome, Option<String>), String> {
    let cancel = CancelToken::new();
    let run = async {
        let secret = state
            .cached_secret(&spec.id)
            .map_err(core_msg)?
            .ok_or_else(|| {
                format!(
                    "No password stored for connection '{}'. Connect to it once in Selene (and save the password) first.",
                    spec.name
                )
            })?;
        let connect_err = |e| format!("Could not connect to '{}': {}", spec.name, core_msg(e));
        let driver = driver_for(spec.driver).map_err(connect_err)?;
        let mut conn = driver.connect(spec, &secret).await.map_err(connect_err)?;
        if let Some(db) = database {
            let switch_err = |e| {
                format!(
                    "Could not switch to database '{db}' on '{}': {}",
                    spec.name,
                    core_msg(e)
                )
            };
            match conn.use_database(db).await {
                Ok(()) => {}
                // No in-session switch (Postgres, SQLite): connect to it instead.
                Err(CoreError::Unsupported(_)) => {
                    drop(conn);
                    let spec = ConnectionSpec {
                        database: Some(db.to_string()),
                        ..spec.clone()
                    };
                    conn = driver.connect(&spec, &secret).await.map_err(switch_err)?;
                }
                Err(e) => return Err(switch_err(e)),
            }
        }
        // The default options bound how much the driver streams (as `query_run`).
        let outcome = conn
            .execute(sql, &ExecOptions::default(), sink, &cancel)
            .await
            .map_err(core_msg)?;
        let current = conn.current_database().await.ok().filter(|d| !d.is_empty());
        Ok((outcome, current))
    };
    match with_limits(run, ct, limit, &cancel).await {
        Ok(res) => res,
        Err(Stop::Cancelled) => Err("query cancelled".into()),
        Err(Stop::TimedOut) => Err(format!("query timed out after {} s", limit.as_secs())),
    }
}

#[tool_router(router = query_router, vis = "pub(crate)")]
impl SeleneMcp {
    /// Connections the agent may use, with their effective access. No secrets.
    #[tool(
        description = "List Selene connections the agent may use: id, name, driver, host, default database and access flags (readResults, runQueries, writesAllowed)."
    )]
    async fn list_connections(&self) -> CallToolResult {
        let specs = match self.app.state::<AppState>().store.list() {
            Ok(specs) => specs,
            Err(e) => return tool_error(core_msg(e)),
        };
        let out: Vec<Value> = specs
            .iter()
            .filter(|s| s.mcp.read_results || s.mcp.run_queries)
            .map(|s| {
                json!({
                    "id": s.id,
                    "name": s.name,
                    "driver": s.driver,
                    "host": s.host,
                    "database": s.database,
                    "readResults": s.mcp.read_results,
                    "runQueries": s.mcp.run_queries,
                    "writesAllowed": access(&s.mcp, s.read_only) == Access::ReadWrite,
                })
            })
            .collect();
        if out.is_empty() {
            return tool_error(NO_ACCESS_AT_ALL);
        }
        CallToolResult::success(vec![ContentBlock::text(Value::from(out).to_string())])
    }

    /// Run a SQL batch on a connection that allows MCP queries.
    #[tool(
        description = "Run a SQL batch on a Selene connection (id or exact name), optionally in `database`. Read-only unless the user allowed writes on that connection. Returns result sets as JSON: the first page of rows per set (`limit`, default the configured max; see totalRows/hasMore/nextOffset) plus a `resultId` for `get_query_rows`. `all: true` returns every row and can be a very large payload."
    )]
    async fn run_query(
        &self,
        Parameters(args): Parameters<RunQueryArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let started = Instant::now();
        let state = self.app.state::<AppState>();

        let specs = match state.store.list() {
            Ok(specs) => specs,
            Err(e) => return tool_error(core_msg(e)),
        };
        let spec = specs
            .iter()
            .find(|s| s.id == args.connection)
            .or_else(|| specs.iter().find(|s| s.name == args.connection));
        let Some(spec) = spec else {
            let msg = not_found_msg(&args.connection);
            self.emit(&args.connection, "blocked", 0, started, Some(&msg));
            return tool_error(msg);
        };
        let level = access(&spec.mcp, spec.read_only);
        if level == Access::Denied {
            let msg = denied_msg(&spec.name);
            self.emit(&spec.name, "blocked", 0, started, Some(&msg));
            return tool_error(msg);
        }

        if let Err(reason) = check_guard(spec.driver, &args.sql, level, &spec.name, spec.read_only)
        {
            tracing::warn!(connection = %spec.id, "MCP query blocked by SQL guard");
            self.emit(&spec.name, "blocked", 0, started, Some(&reason));
            return tool_error(reason);
        }

        let (max_rows, timeout_secs) = {
            let cfg = *self
                .app
                .state::<McpState>()
                .config
                .lock()
                .expect("mcp config lock");
            (cfg.max_rows as usize, cfg.query_timeout_secs)
        };
        let mut sink = CollectSink::new();
        let result = execute(
            &state,
            spec,
            args.database.as_deref(),
            &args.sql,
            &mut sink,
            &ctx.ct,
            Duration::from_secs(u64::from(timeout_secs)),
        )
        .await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let rows = sink.total_rows();

        let (database, error) = match result {
            Ok((outcome, current)) => {
                // The driver's stream cap stops mid-way through the last set.
                if outcome.truncated {
                    if let Some(last) = sink.sets.last_mut() {
                        last.truncated = true;
                    }
                }
                (current, None)
            }
            Err(e) => (None, Some(e)),
        };
        let database = database.or(args.database).or_else(|| spec.database.clone());
        let status = if error.is_some() { "failed" } else { "ok" };
        tracing::info!(connection = %spec.id, status, rows, elapsed_ms, "MCP query ran");
        self.emit(&spec.name, status, rows, started, error.as_deref());

        let limit = args.limit.unwrap_or(max_rows);
        let sets_json: Vec<Value> = sink
            .sets
            .iter()
            .map(|s| page_json(s, 0, limit, args.all))
            .collect();
        // A failed run without sets has nothing to page.
        let result_id = (!sink.sets.is_empty()).then(|| {
            let id = uuid::Uuid::new_v4().to_string();
            let at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            let entry = Arc::new(CachedResult {
                id: id.clone(),
                connection_id: spec.id.clone(),
                connection_name: spec.name.clone(),
                database: database.clone(),
                at,
                sets: std::mem::take(&mut sink.sets),
            });
            cache_push(&mut CACHE.lock().expect("mcp cache lock"), entry);
            id
        });
        let body = json!({
            "connection": spec.name,
            "database": database,
            "status": status,
            "error": error,
            "elapsedMs": elapsed_ms,
            "resultId": result_id,
            "resultSets": sets_json,
        });
        let mut result = CallToolResult::success(vec![ContentBlock::text(body.to_string())]);
        result.is_error = Some(error.is_some());
        result
    }

    /// Page through a cached `run_query` result without re-running it.
    #[tool(
        description = "Get more rows of a `run_query` result by its `resultId`, without re-running the query. Pass `offset`/`limit` (default: configured max rows) or `all: true` for every row from offset (can be a very large payload), and optionally `setIndex`. Only the last 10 results are kept."
    )]
    async fn get_query_rows(
        &self,
        Parameters(args): Parameters<GetQueryRowsArgs>,
    ) -> Result<CallToolResult, String> {
        let cached = CACHE
            .lock()
            .expect("mcp cache lock")
            .iter()
            .find(|c| c.id == args.result_id)
            .cloned()
            .ok_or_else(|| no_cached_msg(&args.result_id))?;
        let state = self.app.state::<AppState>();
        let specs = state.store.list().map_err(core_msg)?;
        recheck(
            specs.iter().find(|s| s.id == cached.connection_id),
            &cached.connection_name,
        )?;
        let limit = args.limit.unwrap_or_else(|| {
            self.app
                .state::<McpState>()
                .config
                .lock()
                .expect("mcp config lock")
                .max_rows as usize
        });
        let offset = args.offset.unwrap_or(0);
        let sets: Vec<&SetOut> = match args.set_index {
            None => cached.sets.iter().collect(),
            Some(i) => vec![cached
                .sets
                .iter()
                .find(|s| s.set_index == i)
                .ok_or_else(|| {
                    let valid: Vec<String> = cached
                        .sets
                        .iter()
                        .map(|s| s.set_index.to_string())
                        .collect();
                    format!(
                        "No result set {i} in this result. Valid setIndex: {}.",
                        valid.join(", ")
                    )
                })?],
        };
        let body = json!({
            "connection": cached.connection_name,
            "database": cached.database,
            "resultId": cached.id,
            "resultSets": sets.iter().map(|s| page_json(s, offset, limit, args.all)).collect::<Vec<_>>(),
        });
        Ok(CallToolResult::success(vec![ContentBlock::text(
            body.to_string(),
        )]))
    }
}

impl SeleneMcp {
    fn emit(
        &self,
        connection_name: &str,
        outcome: &'static str,
        rows: u64,
        started: Instant,
        error: Option<&str>,
    ) {
        let _ = self.app.emit(
            "mcp:query",
            QueryEventPayload {
                connection_name: connection_name.to_string(),
                outcome,
                rows,
                elapsed_ms: started.elapsed().as_millis() as u64,
                error: error.map(str::to_string),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(run_queries: bool, allow_writes: bool) -> McpAccess {
        McpAccess {
            read_results: false,
            run_queries,
            allow_writes,
        }
    }

    #[test]
    fn access_needs_run_queries_and_writes_need_writable_connection() {
        assert_eq!(access(&flags(false, true), false), Access::Denied);
        assert_eq!(access(&flags(true, false), false), Access::ReadOnly);
        assert_eq!(access(&flags(true, true), true), Access::ReadOnly);
        assert_eq!(access(&flags(true, true), false), Access::ReadWrite);
    }

    #[test]
    fn guard_blocks_writes_in_read_only_mode_only() {
        let update = "UPDATE dbo.Widgets SET qty = 1";
        let select = "SELECT 1";
        let d = DriverId::Mssql;
        let g = |sql, a, ro| check_guard(d, sql, a, "Prod", ro);
        assert!(g(update, Access::ReadOnly, false).is_err());
        assert!(g(update, Access::ReadWrite, false).is_ok());
        assert!(g(select, Access::ReadOnly, false).is_ok());
        assert!(g(select, Access::ReadWrite, false).is_ok());
    }

    #[test]
    fn messages_explain_the_reason() {
        let d = DriverId::Mssql;
        let update = "UPDATE dbo.Widgets SET qty = 1";
        let m = check_guard(d, update, Access::ReadOnly, "Prod", false).unwrap_err();
        assert!(m.starts_with("Connection 'Prod' only allows read queries for MCP: "));
        assert!(
            m.ends_with("Enable 'Allow write queries' in its connection dialog to permit this.")
        );
        let m = check_guard(d, update, Access::ReadOnly, "Prod", true).unwrap_err();
        assert!(m.ends_with(" The connection itself is read-only."));
        let m = check_guard(
            d,
            "DROP TABLE dbo.Widgets",
            Access::ReadWrite,
            "Prod",
            false,
        );
        if let Err(m) = m {
            assert!(m.starts_with("Blocked by Selene's SQL guard: "));
        }
        assert_eq!(
            not_found_msg("x"),
            "No connection named or with id 'x'. Call list_connections for the ones MCP may use."
        );
        assert!(
            denied_msg("Prod").starts_with("Connection 'Prod' does not allow MCP to run queries.")
        );
        assert_eq!(reasons_text(&[], "fb"), "fb");
        assert_eq!(reasons_text(&["a".into(), "b".into()], "fb"), "a; b");
    }

    #[test]
    fn dml_only_batch_reports_affected() {
        let mut sink = CollectSink::new();
        tauri::async_runtime::block_on(async {
            sink.on_set_end(0, Some(3)).await;
            sink.on_set_end(0, None).await;
        });
        assert_eq!(sink.sets.len(), 1);
        assert_eq!(sink.sets[0].affected, Some(3));
        assert!(sink.sets[0].columns.is_empty() && sink.sets[0].rows.is_empty());
    }

    #[tokio::test]
    async fn limits_time_out_cancel_and_pass_through() {
        let ct = CancellationToken::new();
        let tiny = Duration::from_millis(20);
        let never = std::future::pending::<()>();

        let cancel = CancelToken::new();
        let r = with_limits(never, &ct, tiny, &cancel).await;
        assert_eq!(r, Err(Stop::TimedOut));
        assert!(cancel.is_cancelled());

        let done = with_limits(async { 7 }, &ct, tiny, &CancelToken::new()).await;
        assert_eq!(done, Ok(7));

        ct.cancel();
        let r = with_limits(
            std::future::pending::<()>(),
            &ct,
            tiny * 100,
            &CancelToken::new(),
        )
        .await;
        assert_eq!(r, Err(Stop::Cancelled));
    }

    #[test]
    fn collector_keeps_and_counts_all_rows() {
        let mut sink = CollectSink::new();
        let row = |n| vec![CellValue::I64(n)];
        tauri::async_runtime::block_on(async {
            sink.on_rows(0, vec![row(1), row(2)]).await;
            sink.on_rows(0, vec![row(3)]).await;
            sink.on_rows(1, vec![row(4)]).await;
        });
        assert_eq!(sink.sets[0].rows.len(), 3);
        assert_eq!(sink.sets[0].total_rows, 3);
        assert_eq!(sink.total_rows(), 4);
    }

    #[test]
    fn paging_metadata() {
        assert_eq!(page_bounds(5, 0, 2, false), (0, 2, Some(2)));
        assert_eq!(page_bounds(5, 4, 2, false), (4, 5, None));
        assert_eq!(page_bounds(5, 2, 2, true), (2, 5, None));
        assert_eq!(page_bounds(5, 5, 2, false), (5, 5, None));
        assert_eq!(page_bounds(5, 9, 2, false), (5, 5, None));
        assert_eq!(page_bounds(5, 1, usize::MAX, false), (1, 5, None));
        let set = SetOut {
            rows: vec![vec![json!(1)], vec![json!(2)], vec![json!(3)]],
            total_rows: 3,
            ..SetOut::default()
        };
        let p = page_json(&set, 1, 1, false);
        assert_eq!(p["rows"], json!([[2]]));
        assert_eq!(p["hasMore"], json!(true));
        assert_eq!(p["nextOffset"], json!(2));
        let p = page_json(&set, 7, 1, false);
        assert_eq!(p["rows"], json!([]));
        assert_eq!(p["hasMore"], json!(false));
        assert!(p["nextOffset"].is_null());
    }

    #[test]
    fn cache_evicts_oldest_at_eleven() {
        let mut cache = VecDeque::new();
        for n in 0..11 {
            cache_push(
                &mut cache,
                Arc::new(CachedResult {
                    id: n.to_string(),
                    connection_id: "c".into(),
                    connection_name: "C".into(),
                    database: None,
                    at: 0,
                    sets: vec![],
                }),
            );
        }
        assert_eq!(cache.len(), 10);
        assert_eq!(cache.front().unwrap().id, "1");
        assert!(no_cached_msg("x").starts_with("No cached query result 'x' (only the last 10"));
    }

    #[test]
    fn recheck_requires_connection_and_run_queries() {
        let spec = |run| {
            let mut s: ConnectionSpec = serde_json::from_str(
                r#"{"id":"c","name":"Prod","driver":"mssql","host":"h","auth":{"method":"none"}}"#,
            )
            .unwrap();
            s.mcp = flags(run, false);
            s
        };
        assert!(recheck(Some(&spec(true)), "Prod").is_ok());
        assert_eq!(recheck(Some(&spec(false)), "Prod"), Err(denied_msg("Prod")));
        assert_eq!(recheck(None, "Prod"), Err(not_found_msg("Prod")));
    }
}
