import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { makeSession, makeThread } from "@/test/utils/workbenchFixtures";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { resetWorkbenchStoreForTests, useWorkbenchStore } from "@/stores/useWorkbenchStore";
import { continueTask, openWorkbench, takeMeThere } from "./workbenchActions";

const focusNotificationSession = vi.fn<(sessionId: string) => Promise<boolean>>();
vi.mock("@/components/notifications/notificationActions", () => ({
  focusNotificationSession: (sessionId: string) => focusNotificationSession(sessionId),
}));

const mockInvoke = invoke as ReturnType<typeof vi.fn>;

describe("workbenchActions", () => {
  beforeEach(() => {
    resetWorkbenchStoreForTests();
    mockInvoke.mockReset();
    mockInvoke.mockResolvedValue(makeThread());
    focusNotificationSession.mockReset();
  });

  it("还没开始的手建卡：先重开认领窗口，再用记下的 CLI 开会话", async () => {
    const openTerminal = vi.fn();
    const thread = makeThread({ id: "m", pendingCli: "codex", sessions: [] });
    await expect(continueTask(thread, openTerminal)).resolves.toBe("resumed");
    expect(mockInvoke).toHaveBeenCalledWith("workbench_update_task", { id: "m", request: { pendingCli: "codex" } });
    expect(openTerminal).toHaveBeenCalledWith(expect.objectContaining({ path: "/repo/alpha", cliTool: "codex", resumeId: undefined }));
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");
  });

  it("会话都关了：用最近的 main 会话 resume，不再走认领", async () => {
    const openTerminal = vi.fn();
    const thread = makeThread({ sessions: [makeSession({ alive: false, resumeId: "r-9", cli: "claude" })] });
    await continueTask(thread, openTerminal);
    expect(mockInvoke).not.toHaveBeenCalledWith("workbench_update_task", expect.anything());
    expect(openTerminal).toHaveBeenCalledWith(expect.objectContaining({ cliTool: "claude", resumeId: "r-9" }));
  });

  it("带我去：会话还在就聚焦过去；跳不过去就退回继续", async () => {
    const openTerminal = vi.fn();
    const live = makeThread({ sessions: [makeSession({ sessionId: "live" })] });
    focusNotificationSession.mockResolvedValueOnce(true);
    await expect(takeMeThere(live, openTerminal)).resolves.toBe("focused");
    expect(useWorkbenchStore.getState().recap?.sessionId).toBe("live");
    expect(openTerminal).not.toHaveBeenCalled();

    focusNotificationSession.mockResolvedValueOnce(false);
    await expect(takeMeThere(live, openTerminal)).resolves.toBe("resumed");
    expect(openTerminal).toHaveBeenCalled();
  });

  it("openWorkbench 切回首页工作台并飞到卡片", () => {
    useWorkbenchStore.getState().setHomeMode("overview");
    openWorkbench("t9");
    expect(useWorkbenchStore.getState().homeMode).toBe("workbench");
    expect(useWorkbenchStore.getState().focusRequest?.taskId).toBe("t9");
    expect(useActivityBarStore.getState().appViewMode).toBe("home");
  });
});
