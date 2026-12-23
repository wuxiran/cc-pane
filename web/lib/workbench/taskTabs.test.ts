import { describe, expect, it } from "vitest";
import { createPanel } from "@/lib/paneTree";
import { makeSession, makeThread } from "@/test/utils/workbenchFixtures";
import type { LayoutEntry, Panel, Tab, TerminalPaneLeaf } from "@/types";
import { findThreadTab, indexTerminalTabs } from "./taskTabs";

function tab(id: string, leaf: Partial<TerminalPaneLeaf>): Tab {
  return {
    id,
    title: id,
    contentType: "terminal",
    projectId: id,
    projectPath: "/repo",
    sessionId: leaf.sessionId ?? null,
    terminalRootPane: { type: "leaf", id: `${id}-leaf`, sessionId: null, ...leaf },
  } as Tab;
}

function layout(id: string, tabs: Tab[], kind: LayoutEntry["kind"] = "normal"): LayoutEntry {
  const rootPane = createPanel(tabs[0]);
  (rootPane as Panel).tabs.push(...tabs.slice(1));
  return { id, name: `name-${id}`, kind, rootPane, activePaneId: rootPane.id };
}

const current = layout("cur", [tab("t-live", { sessionId: "s-live" })]);
const state = {
  currentLayoutId: "cur",
  rootPane: current.rootPane,
  layouts: [
    current,
    layout("hidden", [tab("t-saved", { savedSessionId: "s-saved" }), tab("t-resume", { resumeId: "conv-1" })]),
    layout("star", [tab("t-star", { sessionId: "s-star" })], "starred"),
  ],
};

describe("indexTerminalTabs / findThreadTab", () => {
  const index = indexTerminalTabs(state);

  it("认活会话、没打开的布局里已保存的会话、对话 id", () => {
    expect(index.get("s-live")).toEqual({ tabId: "t-live", layoutId: "cur", layoutName: "name-cur" });
    expect(index.get("s-saved")?.layoutId).toBe("hidden");
    expect(index.get("conv-1")?.tabId).toBe("t-resume");
  });

  it("星标布局只是镜像，不算", () => {
    expect(index.has("s-star")).toBe(false);
  });

  it("会话 id 没对上时按对话 id 找", () => {
    const thread = makeThread({ sessions: [makeSession({ sessionId: "gone", alive: false, resumeId: "conv-1" })] });
    expect(findThreadTab(thread, index)?.tabId).toBe("t-resume");
  });

  it("优先「带我去」的活会话，其次最近的会话", () => {
    const thread = makeThread({
      sessions: [
        makeSession({ sessionId: "s-live", alive: true, role: "main" }),
        makeSession({ sessionId: "s-saved", alive: false }),
      ],
    });
    expect(findThreadTab(thread, index)?.tabId).toBe("t-live");
    const dead = makeThread({
      sessions: [makeSession({ sessionId: "s-live", alive: false }), makeSession({ sessionId: "s-saved", alive: false })],
    });
    expect(findThreadTab(dead, index)?.tabId).toBe("t-saved");
  });

  it("一个都找不到返回 null", () => {
    expect(findThreadTab(makeThread({ sessions: [makeSession({ sessionId: "x", alive: false })] }), index)).toBeNull();
  });
});
