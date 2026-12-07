/** Mirrors every open SQL tab's last run to the MCP backend (`mcp_results_sync`). */

import { mcpResultsSync, type McpTab } from "../../ipc/mcp";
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
  return () => {
    clearTimeout(timer);
    unsubEditor();
    unsubSettings();
  };
}
