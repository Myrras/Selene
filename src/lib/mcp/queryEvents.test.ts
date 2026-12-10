import { beforeEach, describe, expect, it, vi } from "vitest";

import { useToastStore } from "../../state/toastStore";
import { startQueryEvents, type McpQueryEvent } from "./queryEvents";

const unlisten = vi.fn();
let handler: ((e: { payload: McpQueryEvent }) => void) | undefined;

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, cb: typeof handler) => {
    expect(name).toBe("mcp:query");
    handler = cb;
    return Promise.resolve(unlisten);
  }),
}));

describe("startQueryEvents", () => {
  beforeEach(() => useToastStore.setState({ toasts: [] }));

  it("toasts ok runs as success and failures as errors", async () => {
    const stop = await startQueryEvents();

    handler!({
      payload: {
        connectionName: "Dev",
        outcome: "ok",
        rows: 12,
        elapsedMs: 34,
      },
    });
    handler!({
      payload: {
        connectionName: "Prod",
        outcome: "blocked",
        rows: 0,
        elapsedMs: 1,
        error: "read-only",
      },
    });

    const toasts = useToastStore.getState().toasts;
    expect(toasts[0]).toMatchObject({
      kind: "success",
      message: "MCP ran a query on Dev · 12 rows · 34 ms",
    });
    expect(toasts[1]).toMatchObject({
      kind: "error",
      message: "MCP query blocked on Prod",
      detail: "read-only",
    });

    stop();
    expect(unlisten).toHaveBeenCalled();
  });
});
