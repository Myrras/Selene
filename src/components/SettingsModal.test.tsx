import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../ipc/mcp", () => ({
  mcpConfigure: vi.fn(),
  mcpStatus: vi.fn(),
  mcpTokenGet: vi.fn().mockResolvedValue("tok123"),
  mcpTokenRegenerate: vi.fn().mockResolvedValue("tok456"),
  mcpInstallClaude: vi.fn(),
}));

import { mcpInstallClaude } from "../ipc/mcp";
import { useMcpStatus } from "../lib/mcp";
import { useSettingsStore } from "../state/settingsStore";
import { useToastStore } from "../state/toastStore";
import { SettingsModal } from "./SettingsModal";

beforeEach(() => {
  localStorage.clear();
  useSettingsStore.getState().resetSettings();
  useMcpStatus.setState({ status: null });
  useToastStore.setState({ toasts: [] });
});

async function openMcp() {
  render(<SettingsModal open onClose={() => {}} />);
  await userEvent.click(screen.getByRole("tab", { name: "MCP server" }));
}

describe("SettingsModal MCP tab", () => {
  it("toggle updates the store", async () => {
    await openMcp();
    await userEvent.click(
      screen.getByRole("switch", { name: "Enable MCP server" }),
    );
    expect(useSettingsStore.getState().mcp.enabled).toBe(true);
  });

  it("shows status error", async () => {
    useMcpStatus.setState({
      status: { running: false, port: 47821, error: "port in use" },
    });
    await openMcp();
    expect(screen.getByRole("status")).toHaveTextContent("port in use");
  });

  it("copy command uses port and token", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    useSettingsStore.getState().set("mcp", { port: 5000 });
    await openMcp();
    await waitFor(() =>
      expect(screen.getByLabelText("Token")).toHaveValue("tok123"),
    );
    await userEvent.click(
      screen.getByRole("button", { name: /Copy claude mcp add/ }),
    );
    expect(writeText).toHaveBeenCalledWith(
      'claude mcp add --transport http selene http://127.0.0.1:5000/mcp --header "Authorization: Bearer tok123"',
    );
  });

  it("port commits on blur only, not per keystroke", async () => {
    const set = vi.spyOn(useSettingsStore.getState(), "set");
    await openMcp();
    const input = screen.getByLabelText("Port");
    await userEvent.clear(input);
    await userEvent.type(input, "8080");
    expect(input).toHaveValue(8080);
    expect(set).not.toHaveBeenCalled();
    await userEvent.tab();
    expect(useSettingsStore.getState().mcp.port).toBe(8080);
    expect(set).toHaveBeenCalledTimes(1);
  });

  it("query timeout commits on blur", async () => {
    await openMcp();
    const input = screen.getByLabelText("Query timeout (seconds)");
    expect(input).toHaveValue(120);
    await userEvent.clear(input);
    await userEvent.type(input, "30");
    await userEvent.tab();
    expect(useSettingsStore.getState().mcp.queryTimeoutSecs).toBe(30);
  });

  it("invalid text reverts on blur", async () => {
    await openMcp();
    const stored = useSettingsStore.getState().mcp.maxRows;
    const input = screen.getByLabelText("Max rows returned");
    await userEvent.clear(input);
    await userEvent.tab();
    expect(input).toHaveValue(stored);
    expect(useSettingsStore.getState().mcp.maxRows).toBe(stored);
  });

  it("Add to Claude Code calls the wrapper and toasts success", async () => {
    vi.mocked(mcpInstallClaude).mockResolvedValueOnce("ok");
    await openMcp();
    await userEvent.click(
      screen.getByRole("button", { name: "Add to Claude Code" }),
    );
    expect(mcpInstallClaude).toHaveBeenCalled();
    expect(useToastStore.getState().toasts.map((t) => t.message)).toContain(
      "Added to Claude Code (restart Claude Code sessions to load it)",
    );
  });

  it("Add to Claude Code toasts the error", async () => {
    vi.mocked(mcpInstallClaude).mockRejectedValueOnce({
      kind: "mcp",
      message: "Claude Code CLI not found; use Copy command instead",
    });
    await openMcp();
    await userEvent.click(
      screen.getByRole("button", { name: "Add to Claude Code" }),
    );
    await waitFor(() =>
      expect(useToastStore.getState().toasts.map((t) => t.detail)).toContain(
        "Claude Code CLI not found; use Copy command instead",
      ),
    );
  });
});
