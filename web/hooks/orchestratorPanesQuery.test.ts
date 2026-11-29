import { describe, expect, it } from "vitest";
import type { LayoutEntry, Panel, Tab, TerminalPaneLeaf } from "@/types";
import { buildPanesQueryPayload } from "./orchestratorPanesQuery";

function leaf(overrides: Partial<TerminalPaneLeaf>): TerminalPaneLeaf {
  return { type: "leaf", id: "leaf-1", sessionId: null, ...overrides };
}

function terminalTab(id: string, terminalLeaf: TerminalPaneLeaf): Tab {
  return {
    id,
    title: `title-${id}`,
    contentType: "terminal",
    projectId: "p",
    projectPath: "/repo",
    // tab 级拷贝故意留 null：断言解析只看 leaf
    sessionId: null,
    terminalRootPane: terminalLeaf,
    activeTerminalPaneId: terminalLeaf.id,
  };
}

function layout(id: string, tabs: Tab[]): LayoutEntry {
  const panel: Panel = { type: "panel", id: `pane-${id}`, tabs, activeTabId: tabs[0]?.id ?? "" };
  return { id, name: `name-${id}`, rootPane: panel, activePaneId: panel.id };
}

describe("buildPanesQueryPayload", () => {
  it("非当前布局里 savedSessionId 仍活着的终端报 sessionId + detached，而不是 null", () => {
    const payload = buildPanesQueryPayload({
      currentLayoutId: "current",
      layouts: [
        layout("current", [terminalTab("t-cur", leaf({ sessionId: "s-cur", cliTool: "claude", launchId: "launch-cur" }))]),
        layout("other", [
          terminalTab("t-live", leaf({ savedSessionId: "s-live", restoring: true, cliTool: "codex" })),
          terminalTab("t-dead", leaf({ savedSessionId: "s-dead", restoring: true })),
          terminalTab("t-fresh", leaf({})),
        ]),
      ],
      liveness: new Map([
        ["s-cur", { status: "idle" }],
        ["s-live", { status: "thinking" }],
        ["s-dead", { status: "exited" }],
      ]),
    });

    const tabs = payload.layouts.flatMap((item) => item.panes.flatMap((pane) => pane.tabs));
    const byId = new Map(tabs.map((tab) => [tab.id, tab]));
    expect(byId.get("t-cur")).toMatchObject({
      sessionId: "s-cur",
      sessionState: "running",
      cliTool: "claude",
      launchId: "launch-cur",
      terminalSessionIds: ["s-cur"],
    });
    expect(byId.get("t-live")).toMatchObject({
      sessionId: "s-live",
      sessionState: "detached",
      cliTool: "codex",
      terminalSessionIds: ["s-live"],
    });
    // 真没恢复：sessionId 仍为 null，但 sessionState 说明原因
    expect(byId.get("t-dead")).toMatchObject({ sessionId: null, sessionState: "restoring", terminalSessionIds: [] });
    expect(byId.get("t-fresh")).toMatchObject({ sessionId: null, sessionState: "idle" });
  });

  it("保留 list_panes 旧有的兼容字段", () => {
    const payload = buildPanesQueryPayload({
      currentLayoutId: "current",
      layouts: [layout("current", [terminalTab("t1", leaf({ sessionId: "s1" }))]), layout("other", [])],
      liveness: new Map(),
    });
    expect(payload.currentLayoutId).toBe("current");
    expect(payload.layoutCount).toBe(2);
    expect(payload.total).toBe(1);
    expect(payload.panes[0]).toMatchObject({ layoutId: "current", isActive: true, tabCount: 1 });
    expect(payload.layouts[1]).toMatchObject({ id: "other", name: "name-other", isCurrent: false });
  });
});
