import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPanel } from "@/lib/paneTree";
import { usePanesStore } from "@/stores/usePanesStore";
import { mockTauriInvoke, resetTauriInvoke } from "@/test/utils/mockTauriInvoke";
import type { LayoutEntry, Panel, Tab, TerminalPaneLeaf } from "@/types";
import { CLOSE_TAB_EVENT, closeTabById, listenCloseTab } from "./orchestratorCloseTab";

function terminalTab(id: string, opts: { sessionId?: string | null; saved?: string; pinned?: boolean } = {}): Tab {
  const leaf: TerminalPaneLeaf = {
    type: "leaf",
    id: `${id}-leaf`,
    sessionId: opts.sessionId ?? null,
    savedSessionId: opts.saved,
  };
  return {
    id,
    title: `title-${id}`,
    contentType: "terminal",
    projectId: id,
    projectPath: `/tmp/${id}`,
    sessionId: opts.sessionId ?? null,
    terminalRootPane: leaf,
    pinned: opts.pinned,
  } as Tab;
}

function layout(id: string, name: string, tabs: Tab[], kind: LayoutEntry["kind"] = "normal"): LayoutEntry {
  const rootPane = createPanel(tabs[0]);
  (rootPane as Panel).tabs.push(...tabs.slice(1));
  return { id, name, kind, rootPane, activePaneId: rootPane.id };
}

function tabIdsOf(layoutId: string): string[] {
  const state = usePanesStore.getState();
  const entry = state.layouts.find((item) => item.id === layoutId)!;
  const root = layoutId === state.currentLayoutId ? state.rootPane : entry.rootPane;
  return (root as Panel).tabs.map((tab) => tab.id);
}

beforeEach(() => {
  resetTauriInvoke();
  mockTauriInvoke({
    kill_terminal: undefined,
    kill_terminal_idempotent: undefined,
    exit_fullscreen: undefined,
  });
  const current = layout("layout-cur", "当前", [terminalTab("cur-tab", { sessionId: "s-cur" })]);
  usePanesStore.setState({
    rootPane: current.rootPane,
    activePaneId: current.activePaneId,
    layouts: [
      current,
      layout("layout-hidden", "隐藏布局", [
        terminalTab("detached-tab", { saved: "s-detached" }),
        terminalTab("keep-tab", { saved: "s-keep" }),
        terminalTab("pinned-tab", { saved: "s-pinned", pinned: true }),
      ]),
      layout("layout-star", "星标", [terminalTab("star-only", { sessionId: "s-star" })], "starred"),
    ],
    currentLayoutId: "layout-cur",
    closedTabs: [],
    poppedOutTabs: new Set<string>(),
  });
});

describe("closeTabById", () => {
  it("关掉非当前布局里的 detached 标签，回报标题和布局", () => {
    const reply = closeTabById("detached-tab");
    expect(reply).toEqual({
      closed: true,
      tabId: "detached-tab",
      title: "title-detached-tab",
      layoutId: "layout-hidden",
      layoutName: "隐藏布局",
    });
    expect(tabIdsOf("layout-hidden")).toEqual(["keep-tab", "pinned-tab"]);
  });

  it("关掉当前布局的标签", () => {
    // 当前布局只有一个标签，关掉后面板空了也算关掉
    expect(closeTabById("cur-tab").closed).toBe(true);
    expect(tabIdsOf("layout-cur")).not.toContain("cur-tab");
  });

  it("自动化关闭不进用户的撤销栈", () => {
    closeTabById("detached-tab");
    expect(usePanesStore.getState().closedTabs).toHaveLength(0);
  });

  it("固定的标签不关，说明原因", () => {
    const reply = closeTabById("pinned-tab");
    expect(reply.closed).toBe(false);
    expect(reply).toMatchObject({ error: expect.stringContaining("pinned") });
    expect(tabIdsOf("layout-hidden")).toContain("pinned-tab");
  });

  it("找不到 / 空 id / 只在星标布局：不关，说明原因", () => {
    expect(closeTabById("nope")).toMatchObject({ closed: false, error: expect.stringContaining("list_panes") });
    expect(closeTabById("  ")).toMatchObject({ closed: false });
    expect(closeTabById("star-only")).toMatchObject({ closed: false, error: expect.stringContaining("starred") });
  });
});

describe("listenCloseTab", () => {
  it("订阅 orchestrator-close-tab 并回包", async () => {
    const listen = vi.fn().mockResolvedValue(() => undefined);
    await listenCloseTab({ listen } as never);
    expect(listen).toHaveBeenCalledWith(CLOSE_TAB_EVENT, expect.any(Function));
  });
});
