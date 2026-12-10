//! MCP tools over the result snapshots the frontend pushes via
//! `mcp_results_sync`. Only tabs on connections with `mcp.read_results` are
//! readable, re-checked on every call. Failures are tool errors that say why.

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

fn spec_of<'a>(specs: &'a [ConnectionSpec], t: &McpTab) -> Option<&'a ConnectionSpec> {
    let id = t.connection_id.as_deref()?;
    specs.iter().find(|s| s.id == id)
}

/// Pick the tab for `get_result`, or say why the agent cannot read it.
fn select_tab<'a>(
    tabs: &'a [McpTab],
    tab_id: &str,
    specs: &[ConnectionSpec],
) -> Result<(&'a McpTab, String), String> {
    let t = tabs.iter().find(|t| t.tab_id == tab_id).ok_or_else(|| {
        format!("No open tab with id '{tab_id}'. Call list_results for the available tabs.")
    })?;
    if t.status == "idle" {
        return Err(format!(
            "Tab '{}' has no results yet; run its query in Selene first.",
            t.title
        ));
    }
    if t.connection_id.is_none() {
        return Err(format!(
            "Tab '{}' is not connected to a connection.",
            t.title
        ));
    }
    let spec =
        spec_of(specs, t).ok_or("The connection this tab ran on no longer exists.".to_string())?;
    if !spec.mcp.read_results {
        return Err(format!(
            "Connection '{}' does not allow MCP to read results. Enable 'Let MCP read results' in its connection dialog.",
            spec.name
        ));
    }
    Ok((t, spec.name.clone()))
}

/// Visible tabs plus the names of connections that hid some, with counts.
fn list_decision(tabs: &[McpTab], specs: &[ConnectionSpec]) -> Result<Value, String> {
    let allowed: Vec<&str> = specs
        .iter()
        .filter(|s| s.mcp.read_results)
        .map(|s| s.name.as_str())
        .collect();
    if allowed.is_empty() {
        return Err("No connection allows MCP to read results. In Selene, edit a connection and enable 'Let MCP read results' under MCP access.".into());
    }
    let mut visible = Vec::new();
    let mut blocked_tabs = 0usize;
    let mut unconnected = 0usize;
    let mut blocked: Vec<&str> = Vec::new();
    for t in tabs {
        if t.connection_id.is_none() {
            unconnected += 1;
            continue;
        }
        match spec_of(specs, t) {
            Some(s) if s.mcp.read_results => visible.push((t, s.name.clone())),
            Some(s) => {
                blocked_tabs += 1;
                if !blocked.contains(&s.name.as_str()) {
                    blocked.push(&s.name);
                }
            }
            None => {}
        }
    }
    if visible.is_empty() {
        return Err(format!(
            "No open tab has results from a connection MCP may read (allowed: {}). Run a query in Selene on one of these connections.",
            allowed.join(", ")
        ));
    }
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let mut notes = Vec::new();
    if blocked_tabs > 0 {
        let names = blocked
            .iter()
            .map(|n| format!("'{n}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let (noun, verb) = if blocked.len() == 1 {
            ("connection", "does")
        } else {
            ("connections", "do")
        };
        notes.push(format!(
            "{blocked_tabs} tab{} hidden: {noun} {names} {verb} not allow MCP to read results",
            plural(blocked_tabs)
        ));
    }
    if unconnected > 0 {
        notes.push(format!(
            "{unconnected} tab{} without a connection",
            plural(unconnected)
        ));
    }
    let mut out = json!({
        "tabs": list_json(&visible),
        "hiddenTabs": blocked_tabs + unconnected,
    });
    if !notes.is_empty() {
        out["note"] = json!(notes.join("; "));
    }
    Ok(out)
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

fn result_json(
    t: &McpTab,
    connection: &str,
    set_index: Option<u32>,
    max: usize,
) -> Result<Value, String> {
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
        let n = t.result_sets.len();
        return Err(format!(
            "Result set {} does not exist; tab '{}' has {n} set(s) (0..{}).",
            set_index.unwrap_or(0),
            t.title,
            n.saturating_sub(1)
        ));
    }
    let mut m = tab_info(t, connection);
    m.insert("sql".into(), json!(t.sql));
    m.insert("truncated".into(), json!(t.truncated));
    m.insert("rolledBack".into(), json!(t.rolled_back));
    m.insert("sets".into(), Value::Array(sets));
    Ok(Value::Object(m))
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
    fn specs(&self) -> Vec<ConnectionSpec> {
        self.app
            .state::<AppState>()
            .store
            .list()
            .unwrap_or_default()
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
        list_decision(&tabs, &self.specs()).map(|v| v.to_string())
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
        let (t, conn) = select_tab(&tabs, &args.tab_id, &self.specs())?;
        result_json(t, &conn, args.set_index, max).map(|v| v.to_string())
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

    fn specs() -> Vec<ConnectionSpec> {
        vec![spec("on", true), spec("off", false)]
    }

    #[test]
    fn list_cases() {
        let none = [spec("off", false)];
        assert!(list_decision(&[], &none)
            .unwrap_err()
            .starts_with("No connection allows"));
        let e = list_decision(&[tab("b", Some("off"))], &specs()).unwrap_err();
        assert!(e.contains("(allowed: on-name)"), "{e}");
        let v = list_decision(&[tab("a", Some("on"))], &specs()).unwrap();
        assert_eq!(v["tabs"].as_array().unwrap().len(), 1);
        assert_eq!(v["hiddenTabs"], 0);
        assert!(v.get("note").is_none());
        let tabs = [
            tab("a", Some("on")),
            tab("b", Some("off")),
            tab("c", Some("off")),
        ];
        let v = list_decision(&tabs, &specs()).unwrap();
        assert_eq!(v["hiddenTabs"], 2);
        assert_eq!(
            v["note"],
            "2 tabs hidden: connection 'off-name' does not allow MCP to read results"
        );
        assert_eq!(v["tabs"].as_array().unwrap().len(), 1);
        let mut specs = specs();
        specs.push(spec("off2", false));
        let tabs = [
            tab("a", Some("on")),
            tab("b", Some("off")),
            tab("c", Some("off2")),
            tab("d", None),
        ];
        let v = list_decision(&tabs, &specs).unwrap();
        assert_eq!(v["hiddenTabs"], 3);
        assert_eq!(
            v["note"],
            "2 tabs hidden: connections 'off-name', 'off2-name' do not allow MCP to read results; 1 tab without a connection"
        );
    }

    #[test]
    fn select_errors() {
        let mut idle = tab("i", Some("on"));
        idle.status = "idle".into();
        let tabs = [
            tab("a", Some("on")),
            tab("b", Some("off")),
            tab("c", Some("gone")),
            tab("n", None),
            idle,
        ];
        let err = |id| select_tab(&tabs, id, &specs()).unwrap_err();
        assert_eq!(
            err("x"),
            "No open tab with id 'x'. Call list_results for the available tabs."
        );
        assert_eq!(
            err("i"),
            "Tab 'i' has no results yet; run its query in Selene first."
        );
        assert_eq!(err("c"), "The connection this tab ran on no longer exists.");
        assert_eq!(err("n"), "Tab 'n' is not connected to a connection.");
        assert!(err("b").starts_with("Connection 'off-name' does not allow MCP"));
        assert_eq!(select_tab(&tabs, "a", &specs()).unwrap().1, "on-name");
    }

    #[test]
    fn rows_are_capped_and_plain() {
        let t = tab("a", Some("on"));
        let v = result_json(&t, "x", None, 2).unwrap();
        assert_eq!(v["sets"][0]["rows"], json!([[0], [1]]));
        assert_eq!(v["sets"][0]["totalRows"], 5);
        assert_eq!(
            result_json(&t, "x", Some(9), 2).unwrap_err(),
            "Result set 9 does not exist; tab 'a' has 1 set(s) (0..0)."
        );
    }

    #[test]
    fn running_is_not_an_error() {
        let mut t = tab("a", Some("on"));
        t.status = "running".into();
        let v = result_json(&t, "x", None, 2).unwrap();
        assert_eq!(v["status"], "running");
    }
}
