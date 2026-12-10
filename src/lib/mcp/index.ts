/** Starts the in-app MCP server wiring: pushes settings.mcp to the backend and exposes its status. */

import { create } from "zustand";

import { mcpConfigure, type McpStatus } from "../../ipc/mcp";
import { asIpcError } from "../../ipc/types";
import { useSettingsStore } from "../../state/settingsStore";
import { startQueryEvents } from "./queryEvents";
import { startResultsSync } from "./results";

export const useMcpStatus = create<{ status: McpStatus | null }>(() => ({
  status: null,
}));

async function apply(): Promise<void> {
  const { enabled, port, maxRows, queryTimeoutSecs } =
    useSettingsStore.getState().mcp;
  try {
    useMcpStatus.setState({
      status: await mcpConfigure(enabled, port, maxRows, queryTimeoutSecs),
    });
  } catch (e) {
    useMcpStatus.setState({
      status: { running: false, port, error: asIpcError(e).message },
    });
  }
}

export async function startMcp(): Promise<() => void> {
  let last = useSettingsStore.getState().mcp;
  const unsub = useSettingsStore.subscribe((s) => {
    if (s.mcp === last) return;
    last = s.mcp;
    void apply();
  });
  const stopResults = startResultsSync();
  const stopEvents = await startQueryEvents();
  await apply();
  return () => {
    unsub();
    stopResults();
    stopEvents();
  };
}
