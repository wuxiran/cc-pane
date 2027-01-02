import i18n from "@/i18n";
import "@/i18n/tabContextMenuResources";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useTerminalStatusStore } from "@/stores";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import type { TerminalStatusInfo } from "@/types";
import SessionErrorBanner from "./SessionErrorBanner";

const relaunch = vi.hoisted(() => ({
  confirmAndRestartClaudeSession: vi.fn(async () => {}),
  switchClaudeLaunchProfile: vi.fn(async () => {}),
}));
vi.mock("@/hooks/relaunchClaudeTerminals", () => relaunch);

const setStatus = (status: string) =>
  act(() => useTerminalStatusStore.setState({
    statusMap: new Map([["s1", { sessionId: "s1", status } as TerminalStatusInfo]]),
  }));

describe("SessionErrorBanner", () => {
  beforeEach(async () => {
    await i18n.changeLanguage("zh-CN");
    relaunch.confirmAndRestartClaudeSession.mockClear();
    relaunch.switchClaudeLaunchProfile.mockClear();
    useTerminalStatusStore.setState({ statusMap: new Map() });
    useLaunchProfilesStore.setState({
      loaded: true,
      profiles: [
        { id: "p-cur", name: "当前", targetTools: ["claude"] },
        { id: "p-alt", name: "备用账号", targetTools: ["claude"] },
        { id: "p-codex", name: "Codex", targetTools: ["codex"] },
      ] as never,
    });
  });

  it("只在会话出错时出现，回到运行 / 空闲就消失", () => {
    render(<SessionErrorBanner tabId="t1" sessionId="s1" currentProfileId="p-cur" />);
    expect(screen.queryByTestId("terminal-session-error-banner")).toBeNull();
    setStatus("error");
    expect(screen.getByTestId("terminal-session-error-banner")).toHaveTextContent("这一轮以错误结束");
    setStatus("thinking");
    expect(screen.queryByTestId("terminal-session-error-banner")).toBeNull();
  });

  it("「重启会话」原位重开这一格", async () => {
    setStatus("error");
    render(<SessionErrorBanner tabId="t1" sessionId="s1" currentProfileId="p-cur" />);
    await userEvent.click(screen.getByTestId("terminal-session-restart-button"));
    await waitFor(() => expect(relaunch.confirmAndRestartClaudeSession).toHaveBeenCalledWith("t1", "s1"));
  });

  it("「切换运行配置」只列其他能跑 Claude 的配置", async () => {
    setStatus("error");
    render(<SessionErrorBanner tabId="t1" sessionId="s1" currentProfileId="p-cur" />);
    await userEvent.click(screen.getByTestId("terminal-session-switch-profile-button"));
    const item = await screen.findByText("备用账号");
    expect(screen.queryByText("Codex")).toBeNull();
    expect(screen.queryByText("当前")).toBeNull();
    await userEvent.click(item);
    await waitFor(() =>
      expect(relaunch.switchClaudeLaunchProfile).toHaveBeenCalledWith("t1", { id: "p-alt", name: "备用账号" }),
    );
  });
});
