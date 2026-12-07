//! MCP tools over the result snapshots the frontend pushes via
//! `mcp_results_sync`. Only tabs on connections with `mcp.read_results` are
//! visible, re-checked on every call.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::{schemars, tool, tool_router};
use selene_core::export::cell_to_json;
use selene_core::{CellValue, Column, ConnectionSpec};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::Manager;

use crate::state::AppState;

use super::SeleneMcp;

/// One editor tab's last run, as mirrored from the frontend.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpTab {
    pub tab_id: String,
    pub title: String,
    pub connection_id: Option<String>,
    pub database: Option<String>,
    pub status: String,
    pub sql: String,
    pub error: Option<String>,
    pub elapsed_ms: Option<u64>,
    pub truncated: bool,
    pub rolled_back: bool,
    pub result_sets: Vec<McpResultSet>,
}

/// One result set of a tab's run.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpResultSet {
    pub set_index: u32,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<CellValue>>,
    pub affected: Option<u64>,
    pub total_rows: u64,
}

const NOT_FOUND: &str = "tab not found";

/// The tab and its connection name, if the tab is visible to the agent.
/// Hidden and unknown tabs are indistinguishable.
fn visible<'a>(
    tabs: &'a [McpTab],
    tab_id: &str,
    lookup: &impl Fn(&str) -> Option<ConnectionSpec>,
) -> Option<(&'a McpTab, String)> {
    let t = tabs.iter().find(|t| t.tab_id == tab_id)?;
    let spec = lookup(t.connection_id.as_deref()?)?;
    spec.mcp.read_results.then_some((t, spec.name))
}

fn visible_tabs<'a>(
    tabs: &'a [McpTab],
    lookup: &impl Fn(&str) -> Option<ConnectionSpec>,
) -> Vec<(&'a McpTab, String)> {
    tabs.iter()
        .filter_map(|t| visible(tabs, &t.tab_id, lookup))
        .collect()
}

fn tab_info(t: &McpTab, connection: &str) -> serde_json::Map<String, Value> {
    let Value::Object(m) = json!({
        "tabId": t.tab_id, "title": t.title, "connection": connection,
        "database": t.database, "status": t.status, "error": t.error,
        "elapsedMs": t.elapsed_ms,
    }) else {
        unreachable!()
    };
    m
}

fn list_json(tabs: &[(&McpTab, String)]) -> Value {
    Value::Array(
        tabs.iter()
            .map(|(t, c)| {
                let mut m = tab_info(t, c);
                let sets: Vec<Value> = t
                    .result_sets
                    .iter()
                    .map(|s| {
                        json!({"setIndex": s.set_index, "columnCount": s.columns.len(),
                               "totalRows": s.total_rows, "affected": s.affected})
                    })
                    .collect();
                m.insert("sets".into(), Value::Array(sets));
                Value::Object(m)
            })
            .collect(),
    )
}

/// Rows of a set as plain JSON, capped at `max` (the first rows).
fn capped_rows(rows: &[Vec<CellValue>], max: usize) -> Vec<Vec<Value>> {
    rows.iter()
        .take(max)
        .map(|r| r.iter().map(cell_to_json).collect())
        .collect()
}

fn result_json(t: &McpTab, connection: &str, set_index: Option<u32>, max: usize) -> Option<Value> {
    let sets: Vec<Value> = t
        .result_sets
        .iter()
        .filter(|s| set_index.is_none_or(|i| i == s.set_index))
        .map(|s| {
            let cols: Vec<Value> = s
                .columns
                .iter()
                .map(|c| json!({"name": c.name, "type": c.db_type}))
                .collect();
            let rows = capped_rows(&s.rows, max);
            json!({"setIndex": s.set_index, "columns": cols, "totalRows": s.total_rows,
                   "affected": s.affected, "returnedRows": rows.len(), "rows": rows})
        })
        .collect();
    if set_index.is_some() && sets.is_empty() {
        return None;
    }
    let mut m = tab_info(t, connection);
    m.insert("sql".into(), json!(t.sql));
    m.insert("truncated".into(), json!(t.truncated));
    m.insert("rolledBack".into(), json!(t.rolled_back));
    m.insert("sets".into(), Value::Array(sets));
    Some(Value::Object(m))
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "camelCase")]
pub struct GetResultArgs {
    /// Tab id from `list_results`.
    pub tab_id: String,
    /// Result set to return; all sets when omitted.
    pub set_index: Option<u32>,
}

impl SeleneMcp {
    fn lookup(&self) -> impl Fn(&str) -> Option<ConnectionSpec> + '_ {
        |id| self.app.state::<AppState>().store.get(id).ok().flatten()
    }
}

#[tool_router(router = results_router, vis = "pub(crate)")]
impl SeleneMcp {
    #[tool(
        description = "List the open SQL tabs whose results you may read, with their result sets."
    )]
    async fn list_results(&self) -> Result<String, String> {
        let mcp = self.app.state::<super::McpState>();
        let tabs = mcp.results.read().expect("mcp results lock");
        Ok(list_json(&visible_tabs(&tabs, &self.lookup())).to_string())
    }

    #[tool(
        description = "Read the SQL, status and rows (capped) of a tab's last run. Optionally pick one result set."
    )]
    async fn get_result(
        &self,
        Parameters(args): Parameters<GetResultArgs>,
    ) -> Result<String, String> {
        let mcp = self.app.state::<super::McpState>();
        let max = mcp.config.lock().expect("mcp config lock").max_rows as usize;
        let tabs = mcp.results.read().expect("mcp results lock");
        let (t, conn) = visible(&tabs, &args.tab_id, &self.lookup()).ok_or(NOT_FOUND)?;
        result_json(t, &conn, args.set_index, max)
            .map(|v| v.to_string())
            .ok_or_else(|| "result set not found".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(id: &str, read: bool) -> ConnectionSpec {
        let mut s: ConnectionSpec = serde_json::from_str(&format!(
            r#"{{"id":"{id}","name":"{id}-name","driver":"mssql","host":"h","auth":{{"method":"none"}}}}"#
        ))
        .unwrap();
        s.mcp.read_results = read;
        s
    }

    fn tab(id: &str, conn: Option<&str>) -> McpTab {
        McpTab {
            tab_id: id.into(),
            title: id.into(),
            connection_id: conn.map(Into::into),
            database: None,
            status: "done".into(),
            sql: "select 1".into(),
            error: None,
            elapsed_ms: None,
            truncated: false,
            rolled_back: false,
            result_sets: vec![McpResultSet {
                set_index: 0,
                columns: vec![],
                rows: (0..5).map(|n| vec![CellValue::I64(n)]).collect(),
                affected: None,
                total_rows: 5,
            }],
        }
    }

    fn lookup(id: &str) -> Option<ConnectionSpec> {
        match id {
            "on" => Some(spec("on", true)),
            "off" => Some(spec("off", false)),
            _ => None,
        }
    }

    #[test]
    fn visibility_filter() {
        let tabs = [
            tab("a", Some("on")),
            tab("b", Some("off")),
            tab("c", Some("gone")),
            tab("d", None),
        ];
        let v = visible_tabs(&tabs, &lookup);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].0.tab_id.as_str(), v[0].1.as_str()), ("a", "on-name"));
        for id in ["b", "c", "d", "nope"] {
            assert!(visible(&tabs, id, &lookup).is_none(), "{id}");
        }
    }

    #[test]
    fn rows_are_capped_and_plain() {
        let t = tab("a", Some("on"));
        let v = result_json(&t, "x", None, 2).unwrap();
        assert_eq!(v["sets"][0]["rows"], json!([[0], [1]]));
        assert_eq!(v["sets"][0]["totalRows"], 5);
        assert!(result_json(&t, "x", Some(9), 2).is_none());
    }
}
