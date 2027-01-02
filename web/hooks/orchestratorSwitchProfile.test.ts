import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const restoreMock = vi.hoisted(() => vi.fn(async (_leafId?: string) => {}));
vi.mock("./backgroundLayoutRestore", () => ({ runBackgroundLayoutRestore: restoreMock }));

import { createPanel } from "@/lib/paneTree";
import { terminalService } from "@/services";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { mockTauriInvoke, resetTauriInvoke } from "@/test/utils/mockTauriInvoke";
import type { LayoutEntry, Panel, Tab, TerminalPaneLeaf } from "@/types";
import { answerSwitchProfile, switchSessionProfile } from "./orchestratorSwitchProfile";

function claudeTab(id: string, sessionId: string, resumeId?: string): Tab {
  const leaf: TerminalPaneLeaf = { type: "leaf", id: `${id}-leaf`, sessionId, resumeId, launchProfileId: "p-old" };
  return {
    id, title: id, contentType: "terminal", projectId: id, projectPath: `/tmp/${id}`,
    cliTool: "claude", sessionId, resumeId, terminalRootPane: leaf,
  } as Tab;
}

function layout(id: string, tab: Tab): LayoutEntry {
  const rootPane = createPanel(tab);
  return { id, name: id, kind: "normal", rootPane, activePaneId: rootPane.id };
}

function leafIn(layoutId: string): TerminalPaneLeaf {
  const state = usePanesStore.getState();
  const root = layoutId === state.currentLayoutId
    ? state.rootPane
    : state.layouts.find((item) => item.id === layoutId)!.rootPane;
  return (root as Panel).tabs[0].terminalRootPane as TerminalPaneLeaf;
}

describe("switchSessionProfile", () => {
  beforeEach(() => {
    restoreMock.mockClear();
    useLaunchProfilesStore.setState({
      profiles: [
        { id: "p-new", name: "新配置", targetTools: ["claude"] },
        { id: "p-codex", name: "Codex", targetTools: ["codex"] },
      ] as never,
      load: async () => {},
    });
    const current = layout("cur", claudeTab("t-cur", "s-cur", "r-cur"));
    usePanesStore.setState({
      rootPane: current.rootPane,
      activePaneId: current.activePaneId,
      layouts: [current, layout("other", claudeTab("t-other", "s-other", "r-other"))],
      currentLayoutId: "cur",
    });
  });

  afterEach(() => {
    document.body.innerHTML = "";
    vi.restoreAllMocks();
    resetTauriInvoke();
  });

  it("原位换配置：标签 id 与对话 id 不变", async () => {
    const kill = vi.spyOn(terminalService, "killSession").mockResolvedValue(undefined);
    // 当前布局的终端已渲染，会自己重开
    document.body.innerHTML = '<div data-flow-leaf-id="t-cur-leaf"></div>';
    expect(await switchSessionProfile("s-cur", "p-new", 0)).toEqual({ ok: true, tabId: "t-cur", resumeId: "r-cur" });
    expect(kill).toHaveBeenCalledWith("s-cur", "relaunch");
    expect(leafIn("cur")).toMatchObject({ launchProfileId: "p-new", resumeId: "r-cur", sessionId: null });
    expect(restoreMock).not.toHaveBeenCalled();
  });

  it("没渲染的布局只在后台拉起这一格", async () => {
    vi.spyOn(terminalService, "killSession").mockResolvedValue(undefined);
    expect(await switchSessionProfile("s-other", "p-new", 0)).toMatchObject({ ok: true, tabId: "t-other" });
    expect(restoreMock.mock.calls).toEqual([["t-other-leaf"]]);
  });

  it("新会话起来后把它的 id 带回给手机", async () => {
    vi.spyOn(terminalService, "killSession").mockResolvedValue(undefined);
    document.body.innerHTML = '<div data-flow-leaf-id="t-cur-leaf"></div>';
    const pending = switchSessionProfile("s-cur", "p-new", 5000);
    // 模拟 TerminalView 重挂载后 createSession 把新 id 写回 leaf
    await vi.waitFor(() => expect(leafIn("cur").launchProfileId).toBe("p-new"));
    usePanesStore.setState((state) => {
      ((state.rootPane as Panel).tabs[0].terminalRootPane as TerminalPaneLeaf).sessionId = "s-new";
    });
    expect(await pending).toEqual({ ok: true, tabId: "t-cur", resumeId: "r-cur", sessionId: "s-new" });
  });

  it("等不到新会话就不带 sessionId，照样回包", async () => {
    vi.spyOn(terminalService, "killSession").mockResolvedValue(undefined);
    document.body.innerHTML = '<div data-flow-leaf-id="t-cur-leaf"></div>';
    expect(await switchSessionProfile("s-cur", "p-new", 20)).toEqual({ ok: true, tabId: "t-cur", resumeId: "r-cur" });
  });

  it("换不了时说明原因，不碰会话", async () => {
    const kill = vi.spyOn(terminalService, "killSession").mockResolvedValue(undefined);
    expect(await switchSessionProfile("s-cur", "p-codex")).toMatchObject({ code: "PROFILE_NOT_FOUND" });
    expect(await switchSessionProfile("nope", "p-new")).toMatchObject({ code: "SESSION_NOT_FOUND" });
    usePanesStore.setState((state) => {
      const tab = (state.rootPane as Panel).tabs[0];
      tab.resumeId = undefined;
      (tab.terminalRootPane as TerminalPaneLeaf).resumeId = undefined;
    });
    expect(await switchSessionProfile("s-cur", "p-new")).toMatchObject({ code: "NO_CONVERSATION" });
    expect(kill).not.toHaveBeenCalled();
  });

  it("关不掉旧会话时保持原样，并照样回包", async () => {
    vi.spyOn(terminalService, "killSession").mockRejectedValue(new Error("boom"));
    const respond = vi.fn();
    mockTauriInvoke({ respond_orchestrator_query: respond });
    await answerSwitchProfile({ requestId: "q", sessionId: "s-cur", launchProfileId: "p-new" });
    expect(leafIn("cur")).toMatchObject({ sessionId: "s-cur", launchProfileId: "p-old" });
    const reply = respond.mock.calls[0][1] as { requestId: string; data: string };
    expect(reply.requestId).toBe("q");
    expect(JSON.parse(reply.data)).toMatchObject({ ok: false, code: "SWITCH_FAILED" });
  });
  it("空配置 id = 用当前配置重启：不换配置，原位续接", async () => {
    const kill = vi.spyOn(terminalService, "killSession").mockResolvedValue(undefined);
    const prepare = vi.fn(() => ({ accountId: null, results: [{ resumeId: "r-cur", status: "alreadyPresent" }] }));
    mockTauriInvoke({ prepare_claude_relaunch: prepare });
    document.body.innerHTML = '<div data-flow-leaf-id="t-cur-leaf"></div>';
    expect(await switchSessionProfile("s-cur", "", 0)).toEqual({ ok: true, tabId: "t-cur", resumeId: "r-cur" });
    expect(kill).toHaveBeenCalledWith("s-cur", "relaunch");
    expect(prepare).toHaveBeenCalled();
    // 运行配置保持不变
    expect(leafIn("cur")).toMatchObject({ launchProfileId: "p-old", resumeId: "r-cur", sessionId: null });
  });

  it("重启时关不掉旧会话就保持原样", async () => {
    mockTauriInvoke({ prepare_claude_relaunch: () => ({ accountId: null, results: [] }) });
    vi.spyOn(terminalService, "killSession").mockRejectedValue(new Error("boom"));
    expect(await switchSessionProfile("s-cur", "  ")).toMatchObject({ ok: false, code: "SWITCH_FAILED" });
    expect(leafIn("cur")).toMatchObject({ sessionId: "s-cur", launchProfileId: "p-old" });
  });

  it("重启同样要求有可续接的对话", async () => {
    const kill = vi.spyOn(terminalService, "killSession").mockResolvedValue(undefined);
    usePanesStore.setState((state) => {
      const tab = (state.rootPane as Panel).tabs[0];
      tab.resumeId = undefined;
      (tab.terminalRootPane as TerminalPaneLeaf).resumeId = undefined;
    });
    expect(await switchSessionProfile("s-cur", "")).toMatchObject({ code: "NO_CONVERSATION" });
    expect(kill).not.toHaveBeenCalled();
  });
});
