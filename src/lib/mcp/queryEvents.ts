/** Toasts every query the MCP agent runs (or tries to), from the `mcp:query` event. */

import { listen } from "@tauri-apps/api/event";

import { toastError, toastSuccess } from "../../state/toastStore";

/** Payload of `mcp:query` (src-tauri/src/mcp/query.rs). Never carries SQL. */
export interface McpQueryEvent {
  connectionName: string;
  outcome: "ok" | "failed" | "blocked";
  rows: number;
  elapsedMs: number;
  error?: string;
}

export function startQueryEvents(): Promise<() => void> {
  return listen<McpQueryEvent>("mcp:query", ({ payload: e }) => {
    if (e.outcome === "ok") {
      toastSuccess(
        `MCP ran a query on ${e.connectionName} · ${e.rows} rows · ${e.elapsedMs} ms`,
      );
    } else {
      toastError(`MCP query ${e.outcome} on ${e.connectionName}`, e.error);
    }
  });
}
