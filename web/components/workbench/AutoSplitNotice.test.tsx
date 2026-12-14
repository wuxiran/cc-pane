import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import "@/i18n";
import { AppToaster, getToasts, toast } from "@/components/ui/toast";
import { iso, makeSession, makeThread } from "@/test/utils/workbenchFixtures";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { resetWorkbenchStoreForTests, useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { TaskThread } from "@/types/workbench";
import { autoSplitToastId, useAutoSplitNotice } from "./AutoSplitNotice";

const mockInvoke = invoke as ReturnType<typeof vi.fn>;

function Host() {
  useAutoSplitNotice();
  return <AppToaster />;
}

function freshSplit(id: string, how = "system"): TaskThread {
  return makeThread({
    id,
    title: `Task ${id}`,
    createdAt: iso(Date.now()),
    relations: { follows: "old", split: { at: "turn:4", how } },
    sessions: [makeSession({ sessionId: `${id}-s` })],
  });
}

function setThreads(threads: TaskThread[]) {
  act(() => {
    useWorkbenchStore.setState({ threads, loaded: true });
  });
}

describe("useAutoSplitNotice", () => {
  beforeEach(() => {
    resetWorkbenchStoreForTests();
    act(() => toast.dismiss());
    mockInvoke.mockReset();
    useActivityBarStore.getState().setAppViewMode("panes");
  });

  it("启动时已经在的自动切段不提示；之后新切出来的提示一次", () => {
    render(<Host />);
    setThreads([makeThread({ id: "old" }), freshSplit("boot")]);
    expect(getToasts()).toEqual([]);

    setThreads([makeThread({ id: "old" }), freshSplit("boot"), freshSplit("new")]);
    expect(getToasts().map((item) => item.id)).toEqual([autoSplitToastId("new")]);
    // 会话不在任何窗格里：不带窗格号
    expect(screen.getByText("自动切到新任务『Task new』")).toBeInTheDocument();

    // 同一张卡再次出现（例如下一轮重拉）不重复提示
    setThreads([makeThread({ id: "old" }), freshSplit("boot"), freshSplit("new")]);
    expect(getToasts()).toHaveLength(1);
  });

  it("用户自己拆的不提示", () => {
    render(<Host />);
    setThreads([makeThread({ id: "old" })]);
    setThreads([makeThread({ id: "old" }), freshSplit("mine", "user")]);
    expect(getToasts()).toEqual([]);
  });

  it("「定位」打开工作台画布并飞到新卡；「看切换图」打开切换图", () => {
    render(<Host />);
    setThreads([makeThread({ id: "old" })]);
    setThreads([makeThread({ id: "old" }), freshSplit("new")]);

    const actions = screen.getByRole("group", { name: "自动切段操作" });
    fireEvent.click(within(actions).getByRole("button", { name: "定位" }));
    expect(useWorkbenchStore.getState().focusRequest).toMatchObject({ taskId: "new", view: "canvas" });
    expect(useActivityBarStore.getState().appViewMode).toBe("home");
    expect(getToasts()).toEqual([]);

    act(() => toast.dismiss());
    setThreads([makeThread({ id: "old" }), freshSplit("new"), freshSplit("another", "model")]);
    fireEvent.click(screen.getByRole("button", { name: "看切换图" }));
    expect(useWorkbenchStore.getState().focusRequest).toMatchObject({ taskId: "another", view: "switch" });
  });

  it("「撤销」把新卡并回原来那张", async () => {
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "workbench_merge_tasks") return makeThread({ id: "old", title: "Old task" });
      if (cmd === "workbench_list_tasks") return [makeThread({ id: "old", title: "Old task" })];
      return undefined;
    });
    render(<Host />);
    setThreads([makeThread({ id: "old" })]);
    setThreads([makeThread({ id: "old" }), freshSplit("new")]);

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "撤销" }));
    });
    expect(mockInvoke).toHaveBeenCalledWith("workbench_merge_tasks", { source: "new", target: "old" });
    expect(useWorkbenchStore.getState().threads.map((t) => t.id)).toEqual(["old"]);
    expect(screen.getByText("已合并回「Old task」")).toBeInTheDocument();
  });
});
