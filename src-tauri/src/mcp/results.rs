//! MCP tools over the result snapshots the frontend pushes via
//! `mcp_results_sync`. Tools are added in a later slice.

use rmcp::tool_router;
use selene_core::{CellValue, Column};
use serde::{Deserialize, Serialize};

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

#[tool_router(router = results_router, vis = "pub(crate)", allow_empty)]
impl SeleneMcp {}
