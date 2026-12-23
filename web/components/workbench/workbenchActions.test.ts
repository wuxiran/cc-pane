import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { makeSession, makeThread } from "@/test/utils/workbenchFixtures";
import { createPanel } from "@/lib/paneTree";
import { createTab } from "@/stores/panes/createTab";
import { usePanesStore } from "@/stores/usePanesStore";
import type { OpenTerminalOptions } from "@/types";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { createDefaultModulePreferences, useModulePrefsStore } from "@/stores/useModulePrefsStore";
import { useRightDockStore } from "@/stores/useRightDockStore";
import { resetWorkbenchStoreForTests, useWorkbenchStore } from "@/stores/useWorkbenchStore";
import { bindLaunchToTask, continueTask, focusTaskSession, openWorkbench, popOutTask, sendToTask, takeMeThere } from "./workbenchActions";

const popOut = vi.fn<(sessionId: string) => Promise<boolean>>();
const focusNotificationSession = vi.fn<(sessionId: string) => Promise<boolean>>();
vi.mock("@/components/notifications/notificationActions", () => ({
  focusNotificationSession: (sessionId: string) => focusNotificationSession(sessionId),
  popOutOrFocusNotificationSession: (sessionId: string) => popOut(sessionId),
}));

const mockInvoke = invoke as ReturnType<typeof vi.fn>;

describe("workbenchActions", () => {
  beforeEach(() => {
    resetWorkbenchStoreForTests();
    mockInvoke.mockReset();
    mockInvoke.mockResolvedValue(makeThread());
    focusNotificationSession.mockReset();
    useRightDockStore.setState({ visible: false, activeView: "chat" });
    useModulePrefsStore.setState({ preferences: createDefaultModulePreferences() });
  });

  it("worker 小条：能跳到窗格就跳，找不到窗格再弹出独立终端", async () => {
    focusNotificationSession.mockResolvedValueOnce(true);
    await focusTaskSession("w1");
    expect(focusNotificationSession).toHaveBeenCalledWith("w1");
    expect(popOut).not.toHaveBeenCalled();

    focusNotificationSession.mockResolvedValueOnce(false);
    popOut.mockResolvedValueOnce(true);
    await focusTaskSession("w2");
    expect(popOut).toHaveBeenCalledWith("w2");
  });

  it("还没开始的手建卡：先重开认领窗口，再用记下的 CLI 开会话", async () => {
    const openTerminal = vi.fn();
    const thread = makeThread({ id: "m", pendingCli: "codex", sessions: [] });
    await expect(continueTask(thread, openTerminal)).resolves.toBe("resumed");
    expect(mockInvoke).toHaveBeenCalledWith("workbench_update_task", { id: "m", request: { pendingCli: "codex" } });
    expect(openTerminal).toHaveBeenCalledWith(expect.objectContaining({ path: "/repo/alpha", cliTool: "codex", resumeId: undefined }));
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");
  });

  it("面板输入：会话活着就直接提交给它，不跳走也不开新终端", async () => {
    const openTerminal = vi.fn();
    const thread = makeThread({ id: "live", sessions: [makeSession({ sessionId: "s-live", alive: true })] });
    await expect(sendToTask(thread, "  再试一次  ", openTerminal)).resolves.toBe("sent");
    expect(mockInvoke).toHaveBeenCalledWith("submit_to_session", { sessionId: "s-live", text: "再试一次" });
    // 发出去的话立刻进脉络，不等 CLI 回报。
    expect(mockInvoke).toHaveBeenCalledWith("workbench_note_sent_prompt", { taskId: "live", sessionId: "s-live", text: "再试一次" });
    expect(openTerminal).not.toHaveBeenCalled();
  });

  it("面板输入：会话都关了就续上原会话，并把文字当第一句话", async () => {
    const openTerminal = vi.fn();
    const thread = makeThread({
      id: "dead",
      sessions: [makeSession({ sessionId: "s-old", alive: false, resumeId: "resume-1", cli: "claude" })],
    });
    await expect(sendToTask(thread, "接着做", openTerminal)).resolves.toBe("resumed");
    expect(openTerminal).toHaveBeenCalledWith(expect.objectContaining({ resumeId: "resume-1", initialPrompt: "接着做" }));
    expect(mockInvoke).toHaveBeenCalledWith("workbench_note_sent_prompt", { taskId: "dead", sessionId: null, text: "接着做" });
    expect(mockInvoke).not.toHaveBeenCalledWith("submit_to_session", expect.anything());
  });

  it("面板输入：提交失败返回 unavailable（输入框保留文字）", async () => {
    const thread = makeThread({ id: "live", sessions: [makeSession({ sessionId: "s-live", alive: true })] });
    mockInvoke.mockImplementation((command: string) =>
      command === "submit_to_session" ? Promise.reject(new Error("gone")) : Promise.resolve(undefined));
    await expect(sendToTask(thread, "hi", vi.fn())).resolves.toBe("unavailable");
    expect(mockInvoke).not.toHaveBeenCalledWith("workbench_note_sent_prompt", expect.anything());
  });

  it("从卡上开的终端把 launch id 登记到这张卡", async () => {
    const openTerminal = vi.fn();
    const thread = makeThread({ id: "m", pendingCli: "claude", sessions: [] });
    await continueTask(thread, openTerminal);
    const onLaunchId = openTerminal.mock.calls[0]?.[0]?.onLaunchId as (id: string) => void;
    expect(onLaunchId).toBeTypeOf("function");
    onLaunchId("launch-abc");
    expect(mockInvoke).toHaveBeenCalledWith("workbench_expect_launch", { taskId: "m", launchId: "launch-abc" });
  });

  it("登记失败只记日志", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    mockInvoke.mockRejectedValueOnce(new Error("gone"));
    bindLaunchToTask("x")("launch-1");
    await Promise.resolve();
    await Promise.resolve();
    expect(warn).toHaveBeenCalled();
    warn.mockRestore();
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

  it("带我去 / 双击：会话没在跑但标签在没打开的布局里，就切到那个布局，不另开会话", async () => {
    const openTerminal = vi.fn();
    const current = createPanel(createTab({ projectId: "c", projectPath: "/repo/c" }));
    const hiddenTab = createTab({ projectId: "h", projectPath: "/repo/alpha" });
    hiddenTab.terminalRootPane = { type: "leaf", id: "h-leaf", sessionId: null, savedSessionId: "s-old" } as never;
    const hidden = createPanel(hiddenTab);
    usePanesStore.setState({
      currentLayoutId: "l-cur",
      rootPane: current,
      activePaneId: current.id,
      layouts: [
        { id: "l-cur", name: "当前", kind: "normal", rootPane: current, activePaneId: current.id },
        { id: "l-hidden", name: "隐藏", kind: "normal", rootPane: hidden, activePaneId: hidden.id },
      ],
    } as never);
    useActivityBarStore.setState({ appViewMode: "home" });
    const thread = makeThread({ sessions: [makeSession({ sessionId: "s-old", alive: false, resumeId: "r-1" })] });
    await expect(takeMeThere(thread, openTerminal)).resolves.toBe("focused");
    expect(usePanesStore.getState().currentLayoutId).toBe("l-hidden");
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");
    expect(openTerminal).not.toHaveBeenCalled();
  });

  it("继续：续上的会话落到工作空间自己的布局", async () => {
    const openTerminal = vi.fn();
    await continueTask(makeThread({ sessions: [makeSession({ alive: false, resumeId: "r-2" })] }), openTerminal);
    expect(openTerminal).toHaveBeenCalledWith(expect.objectContaining({ layoutPlacement: "workspace", workspaceName: "ws-a" }));
  });

  it("弹出终端：会话还在就直接弹，不续接", async () => {
    popOut.mockReset().mockResolvedValue(true);
    const openTerminal = vi.fn();
    await popOutTask(makeThread({ sessions: [makeSession({ sessionId: "live" })] }), openTerminal);
    expect(popOut).toHaveBeenCalledWith("live");
    expect(openTerminal).not.toHaveBeenCalled();
  });

  it("弹出终端：会话关了就续上，弹新会话再回到画布", async () => {
    popOut.mockReset().mockResolvedValue(true);
    useActivityBarStore.setState({ appViewMode: "home" });
    const openTerminal = vi.fn((opts: OpenTerminalOptions) => {
      opts.onLaunchId?.("launch-new");
      const tab = createTab({ projectId: "p", projectPath: "/repo/alpha", sessionId: "new", launchId: "launch-new" });
      usePanesStore.setState({ rootPane: createPanel(tab) });
    });
    await popOutTask(makeThread({ sessions: [makeSession({ sessionId: "old", alive: false, resumeId: "r-9" })] }), openTerminal);
    expect(popOut).toHaveBeenCalledWith("new");
    expect(useActivityBarStore.getState().appViewMode).toBe("home");
  });

  it("openWorkbench 切回首页工作台并飞到卡片", () => {
    useWorkbenchStore.getState().setHomeMode("overview");
    openWorkbench("t9");
    expect(useWorkbenchStore.getState().homeMode).toBe("workbench");
    expect(useWorkbenchStore.getState().focusRequest?.taskId).toBe("t9");
    expect(useWorkbenchStore.getState().focusRequest?.view).toBeUndefined();
    expect(useActivityBarStore.getState().appViewMode).toBe("home");
  });

  it("openWorkbench 带视图：把视图交给定位请求（看切换图）", () => {
    openWorkbench("t9", "switch");
    expect(useWorkbenchStore.getState().focusRequest).toMatchObject({ taskId: "t9", view: "switch" });
    expect(useActivityBarStore.getState().appViewMode).toBe("home");
  });

  it("openWorkbench：右侧面板正显示工作台时就在那里飞，主区不切首页", () => {
    const preferences = createDefaultModulePreferences();
    useModulePrefsStore.setState({ preferences: { ...preferences, workbench: { enabled: true, position: "rightDock" } } });
    useRightDockStore.setState({ visible: true, activeView: "workbench" });
    useActivityBarStore.setState({ appViewMode: "panes" });
    openWorkbench("t9");
    expect(useWorkbenchStore.getState().focusRequest?.taskId).toBe("t9");
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");
  });
});
