import { describe, expect, it } from "vitest";

import type { EditorTab, ResultState } from "../../state/editorStore";
import { buildMcpTabs } from "./results";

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
