/**
 * Mirrors every open SQL tab's last run to the MCP backend (`mcp_results_sync`)
 * and answers its `mcp:rows-request` for rows past that snapshot.
 */

import { listen } from "@tauri-apps/api/event";

import {
  mcpResultsSync,
  mcpRowsResponse,
  type McpRowsRequest,
  type McpTab,
} from "../../ipc/mcp";
import type { CellValue } from "../../ipc/types";
import { useEditorStore } from "../../state/editorStore";
import { useSettingsStore } from "../../state/settingsStore";

type EditorState = ReturnType<typeof useEditorStore.getState>;

const DEBOUNCE_MS = 300;

/** Snapshot of all sql tabs; rows capped at `maxRows` per set, `totalRows` is the full count. */
export function buildMcpTabs(
  s: Pick<EditorState, "tabs" | "results">,
  maxRows: number,
): McpTab[] {
  return s.tabs
    .filter((t) => t.kind === "sql")
    .map((t) => {
      const r = s.results[t.id];
      return {
        tabId: t.id,
        title: t.title,
        connectionId: r?.connectionId ?? null,
        database: r?.database ?? null,
        status: r?.status ?? "idle",
        sql: r?.sql ?? "",
        error: r?.error ?? null,
        elapsedMs: r?.elapsedMs ?? null,
        truncated: r?.truncated ?? false,
        rolledBack: r?.rolledBack ?? false,
        resultSets: (r?.resultSets ?? []).map((rs) => ({
          setIndex: rs.setIndex,
          columns: rs.columns,
          rows: rs.rows.slice(0, maxRows),
          affected: rs.affected,
          totalRows: rs.rows.length,
        })),
      };
    });
}

/** Cheap change key: ignores the SQL buffer and in-flight row appends. */
export function mcpSyncKey(s: Pick<EditorState, "tabs" | "results">): string {
  return s.tabs
    .map((t) => {
      const r = s.results[t.id];
      return [
        t.id,
        t.title,
        t.kind,
        r?.connectionId,
        r?.database,
        r?.runId,
        r?.status,
        r && r.status !== "running" ? r.rev : "",
      ].join("\u0001");
    })
    .join("\u0002");
}

/** Rows for an `mcp:rows-request`, sliced from the tab's current run. */
export function answerRowsRequest(
  s: Pick<EditorState, "results">,
  req: McpRowsRequest,
): { rows: CellValue[][] | null; error?: string } {
  const r = s.results[req.tabId];
  if (!r) return { rows: null, error: "The tab is no longer open in Selene." };
  const set = r.resultSets.find((rs) => rs.setIndex === req.setIndex);
  if (!set) {
    return {
      rows: null,
      error: `Result set ${req.setIndex} no longer exists; the tab may have re-run.`,
    };
  }
  const end = req.limit == null ? undefined : req.offset + req.limit;
  return { rows: set.rows.slice(req.offset, end) };
}

export function startResultsSync(): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pushedKey: string | undefined;
  const push = () => {
    timer = undefined;
    const { enabled, maxRows } = useSettingsStore.getState().mcp;
    if (!enabled) return;
    const state = useEditorStore.getState();
    pushedKey = mcpSyncKey(state);
    void mcpResultsSync(buildMcpTabs(state, maxRows)).catch(() => {});
  };
  const schedule = () => {
    clearTimeout(timer);
    timer = setTimeout(push, DEBOUNCE_MS);
  };
  const unsubEditor = useEditorStore.subscribe((s) => {
    if (mcpSyncKey(s) !== pushedKey) schedule();
  });
  const unsubSettings = useSettingsStore.subscribe((s, prev) => {
    if (s.mcp === prev.mcp) return;
    pushedKey = undefined; // settings changed: force a re-push
    schedule();
  });
  const unlisten = listen<McpRowsRequest>("mcp:rows-request", ({ payload }) => {
    const { rows, error } = answerRowsRequest(
      useEditorStore.getState(),
      payload,
    );
    void mcpRowsResponse(payload.requestId, rows, error).catch(() => {});
  });
  return () => {
    clearTimeout(timer);
    unsubEditor();
    unsubSettings();
    void unlisten.then((f) => f());
  };
}
