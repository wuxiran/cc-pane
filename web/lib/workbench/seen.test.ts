import { describe, expect, it } from "vitest";
import { iso, makeSession, makeThread, T0 } from "@/test/utils/workbenchFixtures";
import type { PaneNode, Tab } from "@/types";
import { focusedSessionId, isUnseen, seenReportKey } from "./seen";

describe("workbench seen", () => {
  it("一轮结束后没看过 = 未看", () => {
    expect(isUnseen({ lastTurnEndAt: null, lastSeenAt: null })).toBe(false);
    expect(isUnseen({ lastTurnEndAt: iso(T0), lastSeenAt: null })).toBe(true);
    expect(isUnseen({ lastTurnEndAt: iso(T0), lastSeenAt: iso(T0 + 1) })).toBe(false);
    expect(isUnseen({ lastTurnEndAt: iso(T0 + 2), lastSeenAt: iso(T0 + 1) })).toBe(true);
  });

  it("上报键按会话 + 轮次去重，已切走的段不算", () => {
    const thread = makeThread({
      sessions: [
        makeSession({ sessionId: "s1", range: { from: "turn:1", to: "turn:2" }, lastTurnEndAt: iso(T0) }),
        makeSession({ sessionId: "s2", lastTurnEndAt: iso(T0 + 5) }),
      ],
    });
    expect(seenReportKey([thread], "s1")).toBeNull();
    expect(seenReportKey([thread], "s2")).toBe(`s2@${iso(T0 + 5)}`);
    expect(seenReportKey([thread], null)).toBeNull();
  });

  it("从聚焦窗格的活跃标签取终端会话", () => {
    const tab = {
      id: "tab-1",
      title: "x",
      contentType: "terminal",
      projectId: "p",
      projectPath: "/repo",
      sessionId: null,
      terminalRootPane: { type: "leaf", id: "leaf-1", sessionId: "pty-1" },
      activeTerminalPaneId: "leaf-1",
    } as unknown as Tab;
    const root = { type: "panel", id: "pane-1", tabs: [tab], activeTabId: "tab-1" } as PaneNode;
    expect(focusedSessionId(root, "pane-1")).toBe("pty-1");
    expect(focusedSessionId(root, "missing")).toBeNull();
  });
});
