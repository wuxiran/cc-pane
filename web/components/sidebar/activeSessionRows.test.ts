import { describe, expect, it } from "vitest";
import type { LayoutEntry, Panel, Tab, TerminalStatusInfo } from "@/types";
import { selectActiveSessionRows } from "./activeSessionRows";

const tab = (id: string, extra: Partial<Tab> = {}): Tab => ({
  id, title: id, contentType: "terminal", projectId: "p", projectPath: "/p", sessionId: `sess-${id}`, ...extra,
});
const panel = (id: string, tabs: Tab[]): Panel => ({ type: "panel", id, tabs, activeTabId: tabs[0]?.id ?? "" });
const layout = (id: string, name: string, root: Panel, extra: Partial<LayoutEntry> = {}): LayoutEntry => ({
  id, name, rootPane: root, activePaneId: root.id, ...extra,
});
const status = (sessionId: string, state: TerminalStatusInfo["status"]): TerminalStatusInfo => ({
  sessionId, status: state, lastOutputAt: 1, updatedAt: 1,
});

describe("selectActiveSessionRows", () => {
  it("lists live terminal tabs from every layout, current layout first, others labelled by layout name", () => {
    const current = panel("pane-b", [tab("b1")]);
    const rows = selectActiveSessionRows(
      {
        layouts: [
          layout("l-a", "Backend", panel("pane-a", [tab("a1"), tab("a2")])),
          // 当前布局的 layouts[].rootPane 可能是陈旧拷贝：必须读工作副本 rootPane
          layout("l-b", "Solo", panel("pane-b", [])),
        ],
        rootPane: current,
        currentLayoutId: "l-b",
      },
      new Map([["sess-a2", status("sess-a2", "thinking")]]),
    );
    expect(rows).toEqual([
      { tabId: "b1", layoutId: "l-b", layoutName: null, title: "b1", busy: false },
      { tabId: "a1", layoutId: "l-a", layoutName: "Backend", title: "a1", busy: false },
      { tabId: "a2", layoutId: "l-a", layoutName: "Backend", title: "a2", busy: true },
    ]);
  });

  it("skips tabs without a PTY, non-terminal tabs and the starred mirror layout", () => {
    const rows = selectActiveSessionRows(
      {
        layouts: [
          layout("l-a", "Main", panel("pane-a", [])),
          layout("l-star", "Starred", panel("pane-s", [tab("mirror")]), { kind: "starred" }),
        ],
        rootPane: panel("pane-a", [
          tab("live"),
          tab("no-session", { sessionId: null }),
          tab("editor", { contentType: "editor" }),
        ]),
        currentLayoutId: "l-a",
      },
      new Map(),
    );
    expect(rows.map((row) => row.tabId)).toEqual(["live"]);
  });
});
