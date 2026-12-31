// 注意标记接线测试：发射条件与自动清除。
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, it, expect, vi } from "vitest";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTabAttentionStore } from "@/stores/useTabAttentionStore";
import { useTabViewStateStore } from "@/stores/useTabViewStateStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { useStatusSinceStore } from "@/stores/useStatusSinceStore";
import type { Panel, TerminalStatusType } from "@/types";
import { attentionReasonOf, MIN_BUSY_FOR_DONE_MS, useTabAttentionWiring } from "./useTabAttentionWiring";

describe("attentionReasonOf", () => {
  it("三种终态映射到注意原因", () => {
    expect(attentionReasonOf("error")).toBe("error");
    expect(attentionReasonOf("waitingInput")).toBe("waiting-input");
    expect(attentionReasonOf("exited")).toBe("completed");
  });

  it("运行中/空闲态不产生标记", () => {
    expect(attentionReasonOf("thinking")).toBeNull();
    expect(attentionReasonOf("toolRunning")).toBeNull();
    expect(attentionReasonOf("idle")).toBeNull();
    expect(attentionReasonOf("initializing")).toBeNull();
  });
});

describe("attentionReasonOf: agent 一轮跑完", () => {
  it("hook 忙碌态 → idle 且忙够时长 = completed", () => {
    expect(attentionReasonOf("idle", "thinking", MIN_BUSY_FOR_DONE_MS)).toBe("completed");
    expect(attentionReasonOf("idle", "toolRunning", 60_000)).toBe("completed");
    expect(attentionReasonOf("idle", "compacting", 60_000)).toBe("completed");
  });

  it("忙碌太短不算（启动握手 / 秒回）", () => {
    expect(attentionReasonOf("idle", "thinking", MIN_BUSY_FOR_DONE_MS - 1)).toBeNull();
  });

  it("legacy active（PTY 输出推断）→ idle 不算，避免 dev server 刷屏", () => {
    expect(attentionReasonOf("idle", "active", 60_000)).toBeNull();
  });

  it("首次见到就是 idle 不算", () => {
    expect(attentionReasonOf("idle", undefined, 60_000)).toBeNull();
  });
});

function publishStatus(status: TerminalStatusType) {
  act(() => {
    const now = Date.now();
    useTerminalStatusStore.setState({
      statusMap: new Map([["s1", { sessionId: "s1", status, lastOutputAt: now, updatedAt: now }]]),
    });
  });
}

function finishRound() {
  publishStatus("thinking");
  vi.mocked(Date.now).mockReturnValue(Date.now() + MIN_BUSY_FOR_DONE_MS);
  publishStatus("idle");
}

describe("useTabAttentionWiring", () => {
  beforeEach(() => {
    vi.spyOn(Date, "now").mockReturnValue(10_000);
    useTabAttentionStore.setState({ entries: {} });
    useTabViewStateStore.setState({ views: {}, aggregate: {} });
    useTerminalStatusStore.setState({ statusMap: new Map() });
    useStatusSinceStore.setState({ since: {} });
    const rootPane: Panel = {
      type: "panel",
      id: "panel-1",
      activeTabId: "t1",
      tabs: [{ id: "t1", title: "Agent", contentType: "terminal", projectId: "p1", projectPath: "/repo", sessionId: "s1" }],
    };
    usePanesStore.setState({
      rootPane,
      activePaneId: rootPane.id,
      currentLayoutId: "l1",
      layouts: [{ id: "l1", name: "Layout", rootPane, activePaneId: rootPane.id }],
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it.each(["active", "visible", "hidden"] as const)("%s 标签完成后保留待查看标记", (visibility) => {
    useTabViewStateStore.getState().reportView("t1", "primary", visibility);
    renderHook(useTabAttentionWiring);
    finishRound();
    expect(useTabAttentionStore.getState().getAttention("t1")).toEqual({ reason: "completed", at: 13_000 });
  });

  it.each(["primary", "mirror", "popup"] as const)("%s 视图变得可见不会清除完成标记", (role) => {
    renderHook(useTabAttentionWiring);
    finishRound();
    act(() => useTabViewStateStore.getState().reportView("t1", role, "active"));
    expect(useTabAttentionStore.getState().getAttention("t1")?.reason).toBe("completed");
  });

  it.each(["error", "waitingInput"] as const)("后台 %s 提醒仍随标签可见而清除", (status) => {
    renderHook(useTabAttentionWiring);
    publishStatus(status);
    expect(useTabAttentionStore.getState().hasAttention("t1")).toBe(true);
    act(() => useTabViewStateStore.getState().reportView("t1", "primary", "visible"));
    expect(useTabAttentionStore.getState().hasAttention("t1")).toBe(false);
  });

  it.each(["error", "waitingInput"] as const)("可见标签的 %s 不新增提醒", (status) => {
    useTabViewStateStore.getState().reportView("t1", "primary", "active");
    renderHook(useTabAttentionWiring);
    publishStatus(status);
    expect(useTabAttentionStore.getState().hasAttention("t1")).toBe(false);
  });

  it("确认后重复状态和可见性更新不会重新生成完成提醒", () => {
    renderHook(useTabAttentionWiring);
    finishRound();
    act(() => useTabAttentionStore.getState().acknowledgeCompletion("t1", 13_000));
    publishStatus("idle");
    act(() => useTabViewStateStore.getState().reportView("t1", "primary", "active"));
    expect(useTabAttentionStore.getState().hasAttention("t1")).toBe(false);
  });

  it("下一轮完成刷新待查看时间，上一轮的确认不丢弃新结果", () => {
    renderHook(useTabAttentionWiring);
    finishRound();
    finishRound();
    act(() => useTabAttentionStore.getState().acknowledgeCompletion("t1", 13_000));
    expect(useTabAttentionStore.getState().getAttention("t1")).toEqual({ reason: "completed", at: 16_000 });
  });

  it("切换忙碌子状态不会重置整轮计时", () => {
    renderHook(useTabAttentionWiring);
    publishStatus("thinking");
    vi.mocked(Date.now).mockReturnValue(12_000);
    publishStatus("toolRunning");
    vi.mocked(Date.now).mockReturnValue(13_000);
    publishStatus("idle");
    expect(useTabAttentionStore.getState().getAttention("t1")?.reason).toBe("completed");
  });

  it("可见终端退出也产生完成提醒", () => {
    useTabViewStateStore.getState().reportView("t1", "primary", "active");
    renderHook(useTabAttentionWiring);
    publishStatus("exited");
    expect(useTabAttentionStore.getState().getAttention("t1")?.reason).toBe("completed");
  });

  it.each(["thinking", "active"] as const)("%s 的短暂输出不会新增完成提醒", (status) => {
    renderHook(useTabAttentionWiring);
    publishStatus(status);
    vi.mocked(Date.now).mockReturnValue(10_100);
    publishStatus("idle");
    expect(useTabAttentionStore.getState().hasAttention("t1")).toBe(false);
  });

  it("没有标签归属的会话不会生成孤立提醒", () => {
    usePanesStore.setState({ rootPane: { type: "panel", id: "empty", tabs: [], activeTabId: "" } });
    renderHook(useTabAttentionWiring);
    publishStatus("exited");
    expect(useTabAttentionStore.getState().entries).toEqual({});
  });

  it("卸载后停止处理状态和可见性更新", () => {
    const { unmount } = renderHook(useTabAttentionWiring);
    finishRound();
    unmount();
    act(() => useTabAttentionStore.getState().clearAttention("t1"));
    publishStatus("error");
    expect(useTabAttentionStore.getState().hasAttention("t1")).toBe(false);
    act(() => useTabAttentionStore.getState().markAttention("t1", "error"));
    act(() => useTabViewStateStore.getState().reportView("t1", "primary", "active"));
    expect(useTabAttentionStore.getState().getAttention("t1")?.reason).toBe("error");
  });
});
