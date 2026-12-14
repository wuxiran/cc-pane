import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import "@/i18n";
import { getToasts, toast } from "@/components/ui/toast";
import { iso, makeSession, makeThread, T0 } from "@/test/utils/workbenchFixtures";
import { resetWorkbenchStoreForTests, useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { TabAcrossLayoutsLocation } from "@/stores/panesStoreTypes";
import type { PaneNode, Panel } from "@/types";
import {
  AUTO_SPLIT_RECENT_MS,
  autoSplitMessage,
  detectAutoSplits,
  isAutoSplit,
  paneNumberOf,
  undoAutoSplit,
} from "./autoSplit";

const mockInvoke = invoke as ReturnType<typeof vi.fn>;

function autoSplit(id: string, how = "system", createdAt = T0) {
  return makeThread({
    id,
    title: `Task ${id}`,
    createdAt: iso(createdAt),
    relations: { follows: "old", split: { at: "turn:4", how } },
    sessions: [makeSession({ sessionId: `${id}-s`, alive: true })],
  });
}

function panel(id: string, sessionId?: string): Panel {
  const tabs = sessionId ? [{ id: `${id}-tab`, sessionId }] : [];
  return { type: "panel", id, tabs, activeTabId: tabs[0]?.id ?? "" } as unknown as Panel;
}

describe("autoSplit", () => {
  beforeEach(() => {
    resetWorkbenchStoreForTests();
    toast.dismiss();
    mockInvoke.mockReset();
  });

  it("只认系统 / 模型自动切的、且接续了某张卡的任务", () => {
    expect(isAutoSplit(autoSplit("a", "system"))).toBe(true);
    expect(isAutoSplit(autoSplit("b", "model"))).toBe(true);
    expect(isAutoSplit(autoSplit("c", "user"))).toBe(false);
    expect(isAutoSplit(makeThread({ relations: { follows: null, split: { at: "turn:1", how: "system" } } }))).toBe(false);
    expect(isAutoSplit(makeThread({ relations: { follows: "old", split: null } }))).toBe(false);
  });

  it("第一次拿到任务表只记底；之后新出现的、刚切出来的各报一次", () => {
    const threads = [autoSplit("a"), makeThread({ id: "plain" })];
    expect(detectAutoSplits(null, threads, T0, new Set())).toEqual([]);

    const prev = new Set(["plain"]);
    expect(detectAutoSplits(prev, threads, T0 + 1_000, new Set()).map((t) => t.id)).toEqual(["a"]);
    expect(detectAutoSplits(prev, threads, T0 + 1_000, new Set(["a"]))).toEqual([]);
    expect(detectAutoSplits(new Set(["plain", "a"]), threads, T0 + 1_000, new Set())).toEqual([]);
  });

  it("太久以前切的（重启后补拉到的）、用户自己拆的都不报", () => {
    const prev = new Set<string>();
    const stale = autoSplit("old-split", "system", T0 - AUTO_SPLIT_RECENT_MS - 1);
    const manual = autoSplit("manual", "user");
    const fresh = autoSplit("fresh", "model", T0 - AUTO_SPLIT_RECENT_MS + 1);
    expect(detectAutoSplits(prev, [stale, manual, fresh], T0, new Set()).map((t) => t.id)).toEqual(["fresh"]);
  });

  it("窗格序号：会话所在布局里按面板顺序从 1 数；找不到返回 null", () => {
    const target = panel("p2", "a-s");
    const tree = {
      type: "split",
      id: "root",
      direction: "horizontal",
      sizes: [50, 50],
      children: [panel("p1"), { type: "split", id: "inner", direction: "vertical", sizes: [50, 50], children: [target, panel("p3")] }],
    } as unknown as PaneNode;
    const location = { layoutId: "l", layoutName: "L", tree, panel: target, tab: target.tabs[0] } as TabAcrossLayoutsLocation;
    const find = vi.fn((sessionId: string) => (sessionId === "a-s" ? location : null));

    expect(paneNumberOf(autoSplit("a"), find)).toBe(2);
    expect(find).toHaveBeenCalledWith("a-s");
    expect(paneNumberOf(autoSplit("b"), find)).toBeNull();
    expect(paneNumberOf(makeThread({ sessions: [makeSession({ alive: false })] }), find)).toBeNull();
  });

  it("提示文案：有窗格号带上，没有就用不带号的版本", () => {
    const thread = autoSplit("a");
    expect(autoSplitMessage(thread, 3)).toBe("窗格 3 自动切到新任务『Task a』");
    expect(autoSplitMessage(thread, null)).toBe("自动切到新任务『Task a』");
  });

  it("撤销：把新任务并回它接续的那张，再整表重拉", async () => {
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "workbench_merge_tasks") return makeThread({ id: "old", title: "Old task" });
      if (cmd === "workbench_list_tasks") return [makeThread({ id: "old", title: "Old task" })];
      return undefined;
    });
    await expect(undoAutoSplit(autoSplit("a"))).resolves.toBe(true);
    expect(mockInvoke).toHaveBeenCalledWith("workbench_merge_tasks", { source: "a", target: "old" });
    expect(mockInvoke).toHaveBeenCalledWith("workbench_list_tasks", expect.anything());
    expect(useWorkbenchStore.getState().threads.map((t) => t.id)).toEqual(["old"]);
    expect(getToasts().map((item) => item.message)).toContain("已合并回「Old task」");
  });

  it("撤销失败：报错、不重拉", async () => {
    mockInvoke.mockRejectedValue(new Error("boom"));
    await expect(undoAutoSplit(autoSplit("a"))).resolves.toBe(false);
    expect(mockInvoke).not.toHaveBeenCalledWith("workbench_list_tasks", expect.anything());
    expect(getToasts().some((item) => item.kind === "error")).toBe(true);
  });
});
