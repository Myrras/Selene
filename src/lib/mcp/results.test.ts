import { afterEach, describe, expect, it, vi } from "vitest";

import type { EditorTab, ResultState } from "../../state/editorStore";
import { mcpResultsSync } from "../../ipc/mcp";
import { useEditorStore } from "../../state/editorStore";
import { useSettingsStore } from "../../state/settingsStore";
import { answerRowsRequest, buildMcpTabs, startResultsSync } from "./results";

vi.mock("../../ipc/mcp", () => ({
  mcpResultsSync: vi.fn(() => Promise.resolve()),
  mcpRowsResponse: vi.fn(() => Promise.resolve()),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

const tab = (id: string, kind: EditorTab["kind"]) =>
  ({
    id,
    kind,
    title: `T${id}`,
    connectionId: "c1",
    currentDatabase: "db",
  }) as EditorTab;

describe("buildMcpTabs", () => {
  it("skips multiTarget, caps rows, keeps total and maps fields", () => {
    const result = {
      status: "done",
      sql: "select 1",
      connectionId: "c1",
      database: "db",
      error: null,
      elapsedMs: 5,
      truncated: true,
      rolledBack: false,
      resultSets: [
        {
          setIndex: 0,
          columns: [],
          rows: [[1], [2], [3]],
          affected: null,
        },
      ],
    } as unknown as ResultState;
    const out = buildMcpTabs(
      {
        tabs: [tab("1", "sql"), tab("2", "multiTarget")],
        results: { "1": result },
      },
      2,
    );
    expect(out).toHaveLength(1);
    expect(out[0]).toMatchObject({
      tabId: "1",
      title: "T1",
      connectionId: "c1",
      database: "db",
      status: "done",
      sql: "select 1",
      elapsedMs: 5,
      truncated: true,
    });
    expect(out[0].resultSets[0].rows).toEqual([[1], [2]]);
    expect(out[0].resultSets[0].totalRows).toBe(3);
  });
});

describe("buildMcpTabs connection", () => {
  it("uses the run's connection after the tab switches connection", () => {
    const moved = { ...tab("1", "sql"), connectionId: "B" } as EditorTab;
    const r = {
      status: "done",
      connectionId: "A",
      database: "dbA",
      resultSets: [],
    } as unknown as ResultState;
    const [out] = buildMcpTabs({ tabs: [moved], results: { "1": r } }, 10);
    expect(out).toMatchObject({ connectionId: "A", database: "dbA" });
  });
});

describe("startResultsSync", () => {
  afterEach(() => vi.useRealTimers());

  it("pushes on a tab change but not when only the SQL buffer changes", () => {
    vi.useFakeTimers();
    const mcp = useSettingsStore.getState().mcp;
    useSettingsStore.setState({ mcp: { ...mcp, enabled: true } });
    const stop = startResultsSync();
    const base = { ...tab("1", "sql"), sql: "a" } as EditorTab;
    useEditorStore.setState({ tabs: [base], results: {} });
    vi.advanceTimersByTime(400);
    expect(mcpResultsSync).toHaveBeenCalledTimes(1);

    useEditorStore.setState({ tabs: [{ ...base, sql: "ab" }] });
    vi.advanceTimersByTime(400);
    expect(mcpResultsSync).toHaveBeenCalledTimes(1);

    useEditorStore.setState({ tabs: [] });
    vi.advanceTimersByTime(400);
    expect(mcpResultsSync).toHaveBeenCalledTimes(2);
    expect(vi.mocked(mcpResultsSync).mock.calls[1][0]).toEqual([]);
    stop();
  });
});

describe("answerRowsRequest", () => {
  const results = {
    t1: {
      resultSets: [
        {
          setIndex: 0,
          columns: [],
          rows: [[0], [1], [2], [3]],
          affected: null,
        },
      ],
    } as unknown as ResultState,
  };
  const req = (
    tabId: string,
    setIndex: number,
    offset: number,
    limit: number | null,
  ) => ({
    requestId: "r",
    tabId,
    setIndex,
    offset,
    limit,
  });

  it("slices the window, or everything from offset when limit is null", () => {
    expect(answerRowsRequest({ results }, req("t1", 0, 1, 2))).toEqual({
      rows: [[1], [2]],
    });
    expect(answerRowsRequest({ results }, req("t1", 0, 2, null))).toEqual({
      rows: [[2], [3]],
    });
  });

  it("reports a missing tab or set", () => {
    const tab = answerRowsRequest({ results }, req("gone", 0, 0, 1));
    expect(tab.rows).toBeNull();
    expect(tab.error).toMatch(/no longer open/);
    const set = answerRowsRequest({ results }, req("t1", 3, 0, 1));
    expect(set.rows).toBeNull();
    expect(set.error).toMatch(/Result set 3/);
  });
});
