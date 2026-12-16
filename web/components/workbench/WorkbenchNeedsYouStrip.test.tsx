import "@/i18n";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { MINUTE_MS } from "@/lib/workbench/threads";
import { iso, makeSession, needsYouThread, makeThread, T0 } from "@/test/utils/workbenchFixtures";
import { resetWorkbenchStoreForTests, useWorkbenchStore } from "@/stores/useWorkbenchStore";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import WorkbenchNeedsYouStrip from "./WorkbenchNeedsYouStrip";

const focusNotificationSession = vi.fn<(sessionId: string) => Promise<boolean>>();
vi.mock("@/components/notifications/notificationActions", () => ({
  focusNotificationSession: (sessionId: string) => focusNotificationSession(sessionId),
}));

const mockInvoke = invoke as ReturnType<typeof vi.fn>;

describe("WorkbenchNeedsYouStrip", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(T0);
    resetWorkbenchStoreForTests();
    mockInvoke.mockReset();
    mockInvoke.mockResolvedValue(undefined);
    focusNotificationSession.mockReset();
  });
  afterEach(() => vi.useRealTimers());

  it("没有事时只占一行", () => {
    useWorkbenchStore.setState({ threads: [makeThread({ state: "running" })] });
    render(<WorkbenchNeedsYouStrip />);
    expect(screen.getByText(/没有在等你的事/)).toBeInTheDocument();
    expect(screen.queryAllByTestId("workbench-strip-item")).toHaveLength(0);
  });

  it("最多 3 条，按种类排，超出显示「+N 去工作台」并飞到下一张", () => {
    useWorkbenchStore.setState({
      threads: [
        needsYouThread("a", "review", T0 - 5 * MINUTE_MS),
        needsYouThread("b", "reply", T0 - 2 * MINUTE_MS),
        needsYouThread("c", "permission", T0 - 70 * MINUTE_MS),
        needsYouThread("d", "error", T0 - MINUTE_MS),
      ],
    });
    render(<WorkbenchNeedsYouStrip />);
    const items = screen.getAllByTestId("workbench-strip-item");
    expect(items).toHaveLength(3);
    expect(items[0]).toHaveTextContent("Task c");
    expect(items[0]).toHaveTextContent("等授权");
    expect(items[0]).toHaveTextContent("已等 70 分钟");
    expect(items[2]).toHaveTextContent("报错");

    fireEvent.click(screen.getByText("+1 去工作台"));
    expect(useActivityBarStore.getState().appViewMode).toBe("home");
    expect(useWorkbenchStore.getState().focusRequest?.taskId).toBe("a");
    expect(useWorkbenchStore.getState().homeMode).toBe("workbench");
  });

  it("点一条 = 带我去：聚焦会话、标记看过、显示回顾", async () => {
    focusNotificationSession.mockResolvedValue(true);
    useWorkbenchStore.setState({ threads: [needsYouThread("a", "reply", T0)] });
    render(<WorkbenchNeedsYouStrip />);
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /Task a/ }));
    });
    expect(focusNotificationSession).toHaveBeenCalledWith("a-s");
    expect(mockInvoke).toHaveBeenCalledWith("workbench_mark_seen", { sessionId: "a-s" });
    expect(useWorkbenchStore.getState().recap).toMatchObject({ taskId: "a", sessionId: "a-s" });
  });

  it("待验收可以直接收掉：已经关掉的会话也标看过，且不跳转", async () => {
    const ended = { lastTurnEndAt: iso(T0), lastSeenAt: null };
    useWorkbenchStore.setState({
      threads: [
        needsYouThread("a", "review", T0, {
          sessions: [
            makeSession({ sessionId: "a-s", alive: false, ...ended }),
            makeSession({ sessionId: "a-2", ...ended }),
            makeSession({ sessionId: "seen", lastTurnEndAt: iso(T0), lastSeenAt: iso(T0 + 1) }),
          ],
        }),
        needsYouThread("b", "reply", T0),
      ],
    });
    render(<WorkbenchNeedsYouStrip />);
    // 只有待验收能这样收；等回复得去回
    const dismiss = screen.getAllByRole("button", { name: "知道了，不用再提醒" });
    expect(dismiss).toHaveLength(1);
    await act(async () => {
      fireEvent.click(dismiss[0]);
    });
    const seen = mockInvoke.mock.calls.filter(([cmd]) => cmd === "workbench_mark_seen").map(([, args]) => args.sessionId);
    expect(seen.sort()).toEqual(["a-2", "a-s"]);
    expect(focusNotificationSession).not.toHaveBeenCalled();
  });
});
