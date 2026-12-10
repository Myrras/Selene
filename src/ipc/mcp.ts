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

/** Runs `claude mcp add` for Selene's server; resolves to a short success message. */
export function mcpInstallClaude(): Promise<string> {
  return invoke("mcp_install_claude");
}
