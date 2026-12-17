import { beforeEach, describe, expect, it } from "vitest";
import { usePanesStore } from "@/stores";
import { createPanel, collectTerminalLeaves } from "@/lib/paneTree";
import { cleanRehydratedPanes } from "@/stores/panes/layoutLifecycle";
import { resetTestDataCounter } from "@/test/utils/testData";
import type { Panel, TerminalPaneLeaf } from "@/types";
import { consumeFirstPrompt, pendingFirstPrompt } from "./terminalFirstPrompt";

// 回归：工作台新建任务带首句时面板区隐藏，新标签走激活补建路径创建会话，
// 该路径原先一律当恢复处理、丢掉首句，CLI 空等在输入框。

function resetStore() {
  resetTestDataCounter();
  const panel = createPanel();
  usePanesStore.setState({
    rootPane: panel,
    activePaneId: panel.id,
    layouts: [{ id: "layout-1", name: "布局 1", rootPane: panel, activePaneId: panel.id }],
    currentLayoutId: "layout-1",
    closedTabs: [],
  });
}

function openWithPrompt(prompt: string, resumeId?: string): string {
  usePanesStore.getState().openProject({
    projectId: "proj-1",
    launchId: "launch-1",
    projectPath: "/tmp/proj1",
    cliTool: "claude",
    resumeId,
    launchExtras: { initialPrompt: prompt },
  });
  const panel = usePanesStore.getState().rootPane as Panel;
  return panel.tabs[panel.tabs.length - 1].id;
}

function leafOf(tabId: string): TerminalPaneLeaf {
  const tab = usePanesStore.getState().findTabAcrossLayouts(tabId)?.tab;
  return collectTerminalLeaves(tab?.terminalRootPane)[0];
}

/** TerminalTabContent 传给 TerminalView 的那几项。 */
function viewProps(leaf: TerminalPaneLeaf) {
  return {
    restoring: leaf.restoring,
    savedSessionId: leaf.savedSessionId,
    sessionId: leaf.sessionId,
    initialPrompt: leaf.launchExtras?.initialPrompt,
  };
}

describe("pendingFirstPrompt / consumeFirstPrompt", () => {
  beforeEach(resetStore);

  it("delivers the first prompt to a fresh tab's first (deferred) creation exactly once", () => {
    const tabId = openWithPrompt("fix the login bug");
    const first = pendingFirstPrompt(viewProps(leafOf(tabId)));
    expect(first).toBe("fix the login bug");

    consumeFirstPrompt(tabId, first);

    // 之后任何一次重建/激活都拿不到首句
    expect(leafOf(tabId).launchExtras?.initialPrompt).toBeUndefined();
    expect(pendingFirstPrompt(viewProps(leafOf(tabId)))).toBeUndefined();
  });

  it("keeps the prompt for resume-with-prompt launches (sendToTask / continueTask)", () => {
    const tabId = openWithPrompt("continue", "conv-123");
    expect(pendingFirstPrompt(viewProps(leafOf(tabId)))).toBe("continue");
  });

  it("never replays on a real restore or reattach", () => {
    expect(pendingFirstPrompt({ restoring: true, initialPrompt: "p" })).toBeUndefined();
    expect(pendingFirstPrompt({ savedSessionId: "s-1", initialPrompt: "p" })).toBeUndefined();
    expect(pendingFirstPrompt({ sessionId: "s-1", initialPrompt: "p" })).toBeUndefined();
    expect(pendingFirstPrompt({ initialPrompt: "" })).toBeUndefined();
  });

  it("a rehydrated snapshot of a started tab is a restore without the prompt", () => {
    const tabId = openWithPrompt("p");
    const tab = usePanesStore.getState().findTabAcrossLayouts(tabId)!.tab;
    const snapshot = structuredClone(createPanel());
    const copy = structuredClone(tab);
    const leaf = collectTerminalLeaves(copy.terminalRootPane)[0];
    leaf.sessionId = "live-1"; // 首句未清（例如清除失败）时也不能重放
    snapshot.tabs = [copy];
    snapshot.activeTabId = copy.id;

    cleanRehydratedPanes(snapshot);

    const restored = collectTerminalLeaves(snapshot.tabs[0].terminalRootPane)[0];
    expect(restored.restoring).toBe(true);
    expect(pendingFirstPrompt(viewProps(restored))).toBeUndefined();
  });

  it("consume is a no-op without a prompt or tab", () => {
    const tabId = openWithPrompt("keep");
    consumeFirstPrompt(tabId, undefined);
    consumeFirstPrompt(undefined, "keep");
    expect(leafOf(tabId).launchExtras?.initialPrompt).toBe("keep");
  });
});
