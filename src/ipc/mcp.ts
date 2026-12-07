/** Typed wrappers over the in-app MCP server commands (camelCase args, see commands.ts). */

import { invoke } from "@tauri-apps/api/core";

export interface McpStatus {
  running: boolean;
  port: number;
  error: string | null;
}

export function mcpConfigure(
  enabled: boolean,
  port: number,
  maxRows: number,
): Promise<McpStatus> {
  return invoke("mcp_configure", { enabled, port, maxRows });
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
