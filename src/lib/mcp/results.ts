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
        connectionId: t.connectionId,
        database: t.currentDatabase,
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

export function startResultsSync(): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const push = () => {
    timer = undefined;
    const { enabled, maxRows } = useSettingsStore.getState().mcp;
    if (!enabled) return;
    void mcpResultsSync(buildMcpTabs(useEditorStore.getState(), maxRows)).catch(
      () => {},
    );
  };
  const schedule = () => {
    clearTimeout(timer);
    timer = setTimeout(push, DEBOUNCE_MS);
  };
  // Row appends mutate in place and bump `rev`; `results` itself changes
  // reference on status/set changes, which is what we key on. Debounce covers
  // the streaming tail.
  const unsubEditor = useEditorStore.subscribe(schedule);
  const unsubSettings = useSettingsStore.subscribe((s, prev) => {
    if (s.mcp !== prev.mcp) schedule();
  });
  return () => {
    clearTimeout(timer);
    unsubEditor();
    unsubSettings();
  };
}
