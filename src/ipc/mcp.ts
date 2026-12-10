/** Typed wrappers over the in-app MCP server commands (camelCase args, see commands.ts). */

import { invoke } from "@tauri-apps/api/core";

import type { CellValue, Column } from "./types";

export interface McpStatus {
  running: boolean;
  port: number;
  error: string | null;
}

export function mcpConfigure(
  enabled: boolean,
  port: number,
  maxRows: number,
  queryTimeoutSecs: number,
): Promise<McpStatus> {
  return invoke("mcp_configure", { enabled, port, maxRows, queryTimeoutSecs });
}

export function mcpStatus(): Promise<McpStatus> {
  return invoke("mcp_status");
}

export function mcpTokenGet(): Promise<string> {
  return invoke("mcp_token_get");
}

export function mcpTokenRegenerate(): Promise<string> {
  return invoke("mcp_token_regenerate");
}

export interface McpResultSet {
  setIndex: number;
  columns: Column[];
  rows: CellValue[][];
  affected: number | null;
  totalRows: number;
}

/** Mirrors the Rust `McpTab` (serde camelCase). */
export interface McpTab {
  tabId: string;
  title: string;
  connectionId: string | null;
  database: string | null;
  status: string;
  sql: string;
  error: string | null;
  elapsedMs: number | null;
  truncated: boolean;
  rolledBack: boolean;
  resultSets: McpResultSet[];
}

export function mcpResultsSync(tabs: McpTab[]): Promise<void> {
  return invoke("mcp_results_sync", { tabs });
}

/** Payload of `mcp:rows-request` (src-tauri/src/mcp/results.rs); `limit: null` = all rows from `offset`. */
export interface McpRowsRequest {
  requestId: string;
  tabId: string;
  setIndex: number;
  offset: number;
  limit: number | null;
}

/** Answers an `mcp:rows-request` with the rows, or `null` and an error. */
export function mcpRowsResponse(
  requestId: string,
  rows: CellValue[][] | null,
  error?: string,
): Promise<void> {
  return invoke("mcp_rows_response", { requestId, rows, error });
}

/** Runs `claude mcp add` for Selene's server; resolves to a short success message. */
export function mcpInstallClaude(): Promise<string> {
  return invoke("mcp_install_claude");
}
