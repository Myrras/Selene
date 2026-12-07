//! MCP tools that list connections and run queries on them.
//!
//! Access is per connection (`spec.mcp`), re-read from the store on every call.
//! Writes need `allow_writes` and a connection that is not read-only; otherwise
//! the guard only lets plainly read-only batches through. Every run uses its
//! own transient connection, never a UI tab's session, and emits `mcp:query`
//! so the user sees what the agent did. SQL text and rows are never logged.

use std::future::Future;
use std::time::{Duration, Instant};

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

/// One message for "unknown" and "disabled", so an agent cannot probe which
/// connections exist.
const NOT_FOUND: &str = "connection not found or MCP queries disabled";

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
fn check_guard(driver: DriverId, sql: &str, access: Access) -> Result<(), String> {
    let verdict = classify_for(driver, sql, access != Access::ReadWrite);
    let refused = match access {
        Access::ReadWrite => verdict.level == GuardLevel::Block,
        _ => verdict.level != GuardLevel::Info,
    };
    if refused {
        Err(IpcError::blocked(&verdict.reasons).message)
    } else {
        Ok(())
    }
}

/// One result set as returned to the agent.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct SetOut {
    set_index: usize,
    columns: Vec<Value>,
    rows: Vec<Vec<Value>>,
    total_rows: u64,
    truncated: bool,
    affected: Option<u64>,
}

/// Collects rows as plain JSON, keeping at most `cap` per set but counting all.
struct CollectSink {
    cap: usize,
    sets: Vec<SetOut>,
}

impl CollectSink {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            sets: Vec::new(),
        }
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
        let cap = self.cap;
        let set = self.set(set_index);
        for row in rows {
            set.total_rows += 1;
            if set.rows.len() < cap {
                set.rows.push(row.iter().map(cell_to_json).collect());
            }
        }
        set.truncated = set.total_rows > set.rows.len() as u64;
        Flow::Continue
    }

    async fn on_set_end(&mut self, set_index: usize, affected: Option<u64>) -> Flow {
        self.set(set_index).affected = affected;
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

/// Upper bound for one agent query, connect included.
// shortcut: fixed timeout, make it a setting if users ask
const MCP_QUERY_TIMEOUT: Duration = Duration::from_secs(120);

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
            .ok_or("no stored password — connect to it once in Selene first")?;
        let driver = driver_for(spec.driver).map_err(core_msg)?;
        let mut conn = driver.connect(spec, &secret).await.map_err(core_msg)?;
        if let Some(db) = database {
            match conn.use_database(db).await {
                Ok(()) => {}
                // No in-session switch (Postgres, SQLite): connect to it instead.
                Err(CoreError::Unsupported(_)) => {
                    drop(conn);
                    let spec = ConnectionSpec {
                        database: Some(db.to_string()),
                        ..spec.clone()
                    };
                    conn = driver.connect(&spec, &secret).await.map_err(core_msg)?;
                }
                Err(e) => return Err(core_msg(e)),
            }
        }
        // The default options bound how much the driver streams (as `query_run`);
        // the sink then keeps only `max_rows` per set.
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
        CallToolResult::success(vec![ContentBlock::text(Value::from(out).to_string())])
    }

    /// Run a SQL batch on a connection that allows MCP queries.
    #[tool(
        description = "Run a SQL batch on a Selene connection (id or exact name), optionally in `database`. Read-only unless the user allowed writes on that connection. Returns result sets as JSON, rows capped per set (see totalRows/truncated)."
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
            .or_else(|| specs.iter().find(|s| s.name == args.connection))
            .filter(|s| access(&s.mcp, s.read_only) != Access::Denied);
        let Some(spec) = spec else {
            self.emit(&args.connection, "blocked", 0, started, Some(NOT_FOUND));
            return tool_error(NOT_FOUND);
        };

        if let Err(reason) = check_guard(spec.driver, &args.sql, access(&spec.mcp, spec.read_only))
        {
            tracing::warn!(connection = %spec.id, "MCP query blocked by SQL guard");
            self.emit(&spec.name, "blocked", 0, started, Some(&reason));
            return tool_error(reason);
        }

        let max_rows = self
            .app
            .state::<McpState>()
            .config
            .lock()
            .expect("mcp config lock")
            .max_rows as usize;
        let mut sink = CollectSink::new(max_rows);
        let result = execute(
            &state,
            spec,
            args.database.as_deref(),
            &args.sql,
            &mut sink,
            &ctx.ct,
            MCP_QUERY_TIMEOUT,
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

        let body = json!({
            "connection": spec.name,
            "database": database,
            "status": status,
            "error": error,
            "elapsedMs": elapsed_ms,
            "resultSets": sink.sets,
        });
        let mut result = CallToolResult::success(vec![ContentBlock::text(body.to_string())]);
        result.is_error = Some(error.is_some());
        result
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
        assert!(check_guard(d, update, Access::ReadOnly).is_err());
        assert!(check_guard(d, update, Access::ReadWrite).is_ok());
        assert!(check_guard(d, select, Access::ReadOnly).is_ok());
        assert!(check_guard(d, select, Access::ReadWrite).is_ok());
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
    fn collector_caps_rows_but_counts_all() {
        let mut sink = CollectSink::new(2);
        let row = |n| vec![CellValue::I64(n)];
        tauri::async_runtime::block_on(async {
            sink.on_rows(0, vec![row(1), row(2)]).await;
            sink.on_rows(0, vec![row(3)]).await;
            sink.on_set_end(0, None).await;
            sink.on_rows(1, vec![row(4)]).await;
        });
        assert_eq!(sink.sets[0].rows, vec![vec![json!(1)], vec![json!(2)]]);
        assert_eq!(sink.sets[0].total_rows, 3);
        assert!(sink.sets[0].truncated);
        assert_eq!(sink.sets[1].total_rows, 1);
        assert!(!sink.sets[1].truncated);
        assert_eq!(sink.total_rows(), 4);
    }
}
