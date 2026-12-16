// hidden 上报派生逻辑测试（批3 闸门接线）。
import { afterEach, beforeEach, describe, it, expect, vi } from "vitest";
import { renderHook } from "@testing-library/react";
import { deriveHiddenSessions, useHiddenSessionReporter } from "./useHiddenSessionReporter";
import { usePanesStore } from "@/stores";
import { useTabViewStateStore } from "@/stores/useTabViewStateStore";
import { setHiddenTerminalOutputSessions } from "@/services/terminalService";
import type { ViewAggregate } from "@/stores/useTabViewStateStore";
import type { Panel, Tab, TerminalPaneLeaf } from "@/types";

const { invokeIfTauriMock } = vi.hoisted(() => ({ invokeIfTauriMock: vi.fn() }));

vi.mock("@/services/runtime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/runtime")>()),
  isTauriRuntime: () => true,
  invokeIfTauri: invokeIfTauriMock,
}));

function agg(anyVisible: boolean): ViewAggregate {
  return { anyVisible, anyActive: false, foregroundLastSeenAt: null, lastReportedVisible: anyVisible };
}

function tab(id: string, sessionId: string, saved?: string): Tab {
  const leaf: TerminalPaneLeaf = {
    type: "leaf", id: `${id}-leaf`, sessionId,
    ...(saved ? { savedSessionId: saved } : {}),
  };
  return {
    id, title: id, contentType: "terminal", projectId: "p", projectPath: "/tmp/p",
    sessionId, terminalRootPane: leaf, activeTerminalPaneId: leaf.id,
  } as Tab;
}

function panel(id: string, tabs: Tab[]): Panel {
  return { type: "panel", id, tabs, activeTabId: tabs[0]?.id ?? "" };
}

describe("deriveHiddenSessions", () => {
  it("anyVisible=false 的 owner 的会话进隐藏集（含 savedSessionId，与销毁口径一致）", () => {
    const p1 = panel("p1", [tab("t1", "s1", "s1-saved"), tab("t2", "s2")]);
    const hidden = deriveHiddenSessions(
      { t1: agg(false), t2: agg(true) },
      [{ id: "l1", rootPane: p1 }],
      "l1", p1, () => false,
    );
    expect(hidden).toEqual(["s1", "s1-saved"]);
  });

  it("同一会话同时挂在隐藏 tab 与可见 tab 上时不报隐藏（事故 770cae85：可见视图零输出）", () => {
    const p1 = panel("p1", [tab("tab-99e38cb5", "s-shared")]);
    const p2 = panel("p2", [tab("tab-c386f262", "s-shared"), tab("t-bg", "s-bg")]);
    const hidden = deriveHiddenSessions(
      { "tab-99e38cb5": agg(true), "tab-c386f262": agg(false), "t-bg": agg(false) },
      [{ id: "l1", rootPane: p1 }, { id: "l2", rootPane: p2 }],
      "l1", p1, () => false,
    );
    expect(hidden).toEqual(["s-bg"]);
  });

  it("共享会话的另一 owner 尚无聚合记录时同样按可见处理（安全默认）", () => {
    const p1 = panel("p1", [tab("t-hidden", "s-shared"), tab("t-unknown", "s-x", "s-shared")]);
    expect(deriveHiddenSessions(
      { "t-hidden": agg(false) }, [{ id: "l1", rootPane: p1 }], "l1", p1, () => false,
    )).toEqual([]);
  });

  it("文档隐藏（forceAllHidden）时弹出标签仍按会话级可见：共享会话不被掐（评审 P2）", () => {
    const p1 = panel("p1", [tab("t-popped", "s-shared"), tab("t-normal", "s-shared"), tab("t-other", "s-other")]);
    const hidden = deriveHiddenSessions(
      {}, [{ id: "l1", rootPane: p1 }], "l1", p1,
      (tabId) => tabId === "t-popped",
      true,
    );
    expect(hidden).toEqual(["s-other"]);
  });

  it("可见的指针视图不算真实视图：拥有者隐藏时会话照样隐藏", () => {
    const p1 = panel("p1", [tab("t-owner", "s-shared"), tab("t-pointer", "", "s-shared")]);
    const hidden = deriveHiddenSessions(
      { "t-owner": agg(false), "t-pointer": agg(true) },
      [{ id: "l1", rootPane: p1 }], "l1", p1, () => false, false,
      (_layoutId, tabId) => tabId === "t-pointer",
    );
    expect(hidden).toEqual(["s-shared"]);
  });

  it("可见的阻断格子（canOwn=false）不算真实视图：真实终端隐藏时会话照样隐藏", () => {
    const blocked = tab("t-blocked", "", "s-shared");
    (blocked.terminalRootPane as { restoreBlockedReason?: string }).restoreBlockedReason = "missing-provenance";
    const p1 = panel("p1", [tab("t-owner", "s-shared"), blocked]);
    const hidden = deriveHiddenSessions(
      { "t-owner": agg(false), "t-blocked": agg(true) },
      [{ id: "l1", rootPane: p1 }], "l1", p1, () => false,
    );
    expect(hidden).toEqual(["s-shared"]);
  });

  it("指针判定带布局：跨布局同 id 副本按各自布局判", () => {
    const pa = panel("pa", [tab("t-dup", "", "s-dup")]);
    const pb = panel("pb", [tab("t-dup", "", "s-dup")]);
    const seen: string[] = [];
    deriveHiddenSessions(
      { "t-dup": agg(true) },
      [{ id: "la", rootPane: pa }, { id: "lb", rootPane: pb }], "la", pa, () => false, false,
      (layoutId) => { seen.push(layoutId); return false; },
    );
    expect(seen).toEqual(["la", "lb"]);
  });

  it("**无聚合记录的 owner 不进隐藏集**——安全默认，宁可多推流也不错杀", () => {
    const p1 = panel("p1", [tab("t-unknown", "s-x")]);
    expect(deriveHiddenSessions({}, [{ id: "l1", rootPane: p1 }], "l1", p1, () => false)).toEqual([]);
  });

  it("selfchat 命名空间不参与（它没有 daemon 镜像诉求）", () => {
    const p1 = panel("p1", []);
    expect(deriveHiddenSessions(
      { "selfchat:abc": agg(false) },
      [{ id: "l1", rootPane: p1 }], "l1", p1, () => false,
    )).toEqual([]);
  });

  it("跨布局收集：非当前布局的隐藏标签也计入", () => {
    const p1 = panel("p1", [tab("t1", "s1")]);
    const p2 = panel("p2", [tab("t2", "s2")]);
    const hidden = deriveHiddenSessions(
      { t1: agg(false), t2: agg(false) },
      [{ id: "l1", rootPane: p1 }, { id: "l2", rootPane: p2 }],
      "l1", p1, () => false,
    );
    expect(hidden).toEqual(["s1", "s2"]);
  });

  it("输出排序稳定（同值去抖比较依赖它）", () => {
    const p1 = panel("p1", [tab("tb", "s-b"), tab("ta", "s-a")]);
    const hidden = deriveHiddenSessions(
      { ta: agg(false), tb: agg(false) },
      [{ id: "l1", rootPane: p1 }], "l1", p1, () => false,
    );
    expect(hidden).toEqual(["s-a", "s-b"]);
  });

  it("**弹出标签排除**：主窗口切走也不报隐藏（弹窗在另一上下文，掐了它会冻结）", () => {
    const p1 = panel("p1", [tab("t-popped", "s-popped"), tab("t-normal", "s-normal")]);
    const hidden = deriveHiddenSessions(
      { "t-popped": agg(false), "t-normal": agg(false) },
      [{ id: "l1", rootPane: p1 }],
      "l1", p1,
      (tabId) => tabId === "t-popped",
    );
    expect(hidden).toEqual(["s-normal"]);
  });
});

describe("useHiddenSessionReporter", () => {
  const LEFT = "tab-left";
  const RIGHT = "tab-right";

  function reports(): string[][] {
    return invokeIfTauriMock.mock.calls
      .filter(([command]) => command === "set_hidden_terminal_sessions")
      .map(([, args]) => (args as { sessions: string[] }).sessions);
  }

  function lastReport(): string[] | undefined {
    const all = reports();
    return all[all.length - 1];
  }

  function setVisible(left: boolean, right: boolean) {
    useTabViewStateStore.setState({
      aggregate: { [LEFT]: agg(left), [RIGHT]: agg(right) },
    });
  }

  beforeEach(() => {
    vi.useFakeTimers();
    invokeIfTauriMock.mockReset().mockResolvedValue(undefined);
    const rootPane = panel("panel-1", [tab(LEFT, "s-left"), tab(RIGHT, "s-right")]);
    usePanesStore.setState({
      rootPane,
      currentLayoutId: "layout-1",
      layouts: [{ id: "layout-1", rootPane }],
      poppedOutTabs: new Set<string>(),
    } as never);
    setVisible(true, false);
  });

  afterEach(() => {
    vi.useRealTimers();
    setHiddenTerminalOutputSessions([]);
  });

  it("解除隐藏立即上报：快照请求必须排在 daemon 恢复投递之后", async () => {
    renderHook(() => useHiddenSessionReporter());
    await vi.advanceTimersByTimeAsync(150);
    expect(lastReport()).toEqual(["s-right"]);

    setVisible(true, true);

    expect(lastReport()).toEqual([]);
  });

  it("新增隐藏仍走去抖：高频切换不必每次打到 daemon", async () => {
    renderHook(() => useHiddenSessionReporter());
    await vi.advanceTimersByTimeAsync(150);
    const before = reports().length;

    setVisible(false, false);
    expect(reports().length).toBe(before);

    await vi.advanceTimersByTimeAsync(150);
    expect(lastReport()).toEqual(["s-left", "s-right"]);
  });
});
