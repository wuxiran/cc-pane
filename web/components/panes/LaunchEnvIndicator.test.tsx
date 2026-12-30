import i18n from "@/i18n";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ActiveTerminalContext } from "@/hooks/useActiveTerminalSession";
import { sessionLaunchEnvService } from "@/services/sessionLaunchEnvService";
import { useTerminalStatusStore } from "@/stores";
import type { TerminalStatusInfo } from "@/types";
import LaunchEnvIndicator from "./LaunchEnvIndicator";

vi.mock("@/services/sessionLaunchEnvService", () => ({ sessionLaunchEnvService: { get: vi.fn() } }));
const get = vi.mocked(sessionLaunchEnvService.get);

const context = { sessionId: "s1", cliTool: "claude" } as ActiveTerminalContext;
const setStatus = (status: string) =>
  act(() => useTerminalStatusStore.setState({
    statusMap: new Map([["s1", { sessionId: "s1", status } as TerminalStatusInfo]]),
  }));

describe("LaunchEnvIndicator", () => {
  beforeEach(async () => {
    await i18n.changeLanguage("zh-CN");
    get.mockReset();
    useTerminalStatusStore.setState({ statusMap: new Map() });
  });

  it("shows the launcher and config directory, with full paths on hover", async () => {
    get.mockResolvedValue({
      launcher: "wrapper",
      command: "/Users/me/bin/wrapper",
      configDir: "/Users/me/.wrap/claude/accounts/work/config",
      configDirObserved: true,
    });
    render(<LaunchEnvIndicator terminalContext={context} />);
    const label = await screen.findByTestId("launch-env-indicator");
    expect(label).toHaveTextContent("wrapper · ~/.wrap/…/work/config");
    await userEvent.hover(label);
    const [tooltip] = await screen.findAllByTestId("launch-env-tooltip");
    expect(tooltip).toHaveTextContent("~/bin/wrapper");
    expect(tooltip).toHaveTextContent("~/.wrap/claude/accounts/work/config");
  });

  it("does not repeat the CLI name when it was launched directly", async () => {
    get.mockResolvedValue({ launcher: "claude", command: "/bin/claude", configDir: "/Users/me/.claude" });
    render(<LaunchEnvIndicator terminalContext={context} />);
    expect((await screen.findByTestId("launch-env-indicator")).textContent).toBe("~/.claude");
  });

  it("asks again on status changes only until the directory is confirmed", async () => {
    get.mockResolvedValueOnce({ launcher: "wrapper", command: "wrapper" });
    render(<LaunchEnvIndicator terminalContext={context} />);
    expect((await screen.findByTestId("launch-env-indicator")).textContent).toBe("wrapper");

    get.mockResolvedValue({ launcher: "wrapper", command: "wrapper", configDir: "/Users/me/.claude", configDirObserved: true });
    setStatus("thinking");
    await waitFor(() => expect(screen.getByTestId("launch-env-indicator")).toHaveTextContent("~/.claude"));
    const calls = get.mock.calls.length;
    setStatus("idle");
    expect(get).toHaveBeenCalledTimes(calls);
  });

  it("renders nothing for shells and when the backend cannot answer", async () => {
    get.mockResolvedValue(null);
    const { rerender } = render(<LaunchEnvIndicator terminalContext={{ ...context, cliTool: "none" }} />);
    expect(get).not.toHaveBeenCalled();
    rerender(<LaunchEnvIndicator terminalContext={context} />);
    await waitFor(() => expect(get).toHaveBeenCalled());
    expect(screen.queryByTestId("launch-env-indicator")).toBeNull();
  });
});
