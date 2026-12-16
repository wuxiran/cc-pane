import "@/stores";
import { act, renderHook } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { focusNotificationSession } from "@/components/notifications/notificationActions";
import { navigateToSettings } from "@/components/settings/settingsNavigation";
import { DEFAULT_CCCHAN_SETTINGS, useCCChanStore } from "@/stores/useCCChanStore";
import { useCCChanActions } from "./useCCChanActions";
vi.mock("@/components/notifications/notificationActions", () => ({ focusNotificationSession: vi.fn(async () => true) }));
vi.mock("@/components/settings/settingsNavigation", () => ({ navigateToSettings: vi.fn() }));
vi.mock("@/services/runtime", async (original) => ({ ...await original<object>(), getCurrentWindowIfTauri: () => null }));
const handlers = new Map<string, (event: { payload: unknown }) => void>();
beforeEach(() => {
  handlers.clear(); vi.clearAllMocks();
  vi.mocked(getCurrentWebview().listen).mockImplementation(async (name, handler) => {
    handlers.set(name, handler as (event: { payload: unknown }) => void);
    return () => { handlers.delete(name); };
  });
});
it("connects pet settings and session-dot actions to the main window", async () => {
  renderHook(useCCChanActions);
  await act(async () => {
    handlers.get("ccchan:open-settings")!({ payload: null });
    handlers.get("ccchan:focus-session")!({ payload: { sessionId: "session-1" } });
  });
  expect(navigateToSettings).toHaveBeenCalledWith({ paneId: "ccchan" });
  expect(focusNotificationSession).toHaveBeenCalledWith("session-1");
});
it("updates the toolbar when the pet window hides itself", async () => {
  renderHook(useCCChanActions);
  useCCChanStore.setState({ settings: { ...DEFAULT_CCCHAN_SETTINGS, windowVisible: true } });
  await act(async () => handlers.get("ccchan:settings-updated")!({ payload: DEFAULT_CCCHAN_SETTINGS }));
  expect(useCCChanStore.getState().settings.windowVisible).toBe(false);
});
it("builds the pet session directory from tab titles and view state", async () => {
  const { buildSessionDirectory } = await import("./useCCChanActions");
  const { usePanesStore } = await import("@/stores");
  const { useTabViewStateStore } = await import("@/stores/useTabViewStateStore");
  const { useTerminalStatusStore } = await import("@/stores/useTerminalStatusStore");
  useTerminalStatusStore.setState({
    statusMap: new Map([
      ["s1", { sessionId: "s1", status: "idle", lastOutputAt: 0, updatedAt: 0 }],
      ["orphan", { sessionId: "orphan", status: "idle", lastOutputAt: 0, updatedAt: 0 }],
    ]),
  });
  const find = vi.spyOn(usePanesStore.getState(), "findTabBySessionAcrossLayouts");
  find.mockImplementation((sessionId: string) => (sessionId === "s1"
    ? {
      tab: { id: "tab-1", title: "修复登录" },
      panel: { id: "panel-1" },
      layoutName: "布局 A",
      tree: {
        type: "split", id: "root", direction: "horizontal", sizes: [50, 50],
        children: [
          { type: "panel", id: "panel-0", tabs: [], activeTabId: "" },
          { type: "panel", id: "panel-1", tabs: [], activeTabId: "tab-1" },
        ],
      },
    } as never
    : null));
  const active = vi.spyOn(usePanesStore.getState(), "activePane")
    .mockReturnValue({ type: "panel", id: "panel-1", tabs: [], activeTabId: "tab-1" });
  useTabViewStateStore.getState().reportView("tab-1", "primary", "active");
  expect(buildSessionDirectory(true)).toEqual([
    { sessionId: "s1", title: "修复登录", projectName: null, cli: null, viewed: true, lastInputAt: null, active: true, inLayout: true, layoutName: "布局 A", paneIndex: 2, lastPrompt: null, lastPromptAt: null, turnStartedAt: null },
    // 没有标签的会话也列出；没有任何元数据时才用 id 前缀
    { sessionId: "orphan", title: "orphan", projectName: null, cli: null, viewed: false, lastInputAt: null, active: false, inLayout: false, layoutName: null, paneIndex: null, lastPrompt: null, lastPromptAt: null, turnStartedAt: null },
  ]);
  expect(buildSessionDirectory(false)[0].viewed).toBe(false);
  const { useSessionPromptStore } = await import("@/stores/useSessionPromptStore");
  useSessionPromptStore.getState().markTurnStarted("s1", 100);
  useSessionPromptStore.getState().setPrompt("s1", "修一下登录页", false, 100);
  expect(buildSessionDirectory(true)[0]).toMatchObject({ lastPrompt: "修一下登录页", lastPromptAt: 100, turnStartedAt: 100 });
  useSessionPromptStore.setState({ prompts: {}, promptAt: {}, turnStartedAt: {} });
  const { useTerminalInputActivityStore } = await import("@/stores/useTerminalInputActivityStore");
  useTerminalInputActivityStore.getState().recordInput("s1", "idle", 1234);
  expect(buildSessionDirectory(true)[0].lastInputAt).toBe(1234);
  useTerminalInputActivityStore.getState().clearSession("s1");
  find.mockRestore();
  active.mockRestore();
});
it("names tabless sessions from the resume binding + session index", async () => {
  const { buildSessionDirectory, collectDirectoryResumeIds } = await import("./useCCChanActions");
  const { useTerminalStatusStore } = await import("@/stores/useTerminalStatusStore");
  const { useResumeBindingStore } = await import("@/stores/useResumeBindingStore");
  const { usePanesStore } = await import("@/stores");
  useTerminalStatusStore.setState({
    statusMap: new Map([["phone-1", { sessionId: "phone-1", status: "idle", lastOutputAt: 0, updatedAt: 0 }]]),
  });
  const find = vi.spyOn(usePanesStore.getState(), "findTabBySessionAcrossLayouts").mockReturnValue(null);
  useResumeBindingStore.getState().recordBinding("phone-1", "resume-1", "hook");
  expect(collectDirectoryResumeIds()).toEqual(["resume-1"]);
  const labels = new Map([["resume-1", { title: "", firstPrompt: "修一下告警", cliTool: "codex", projectName: "new-api" }]]);
  expect(buildSessionDirectory(false, labels)[0]).toMatchObject({
    sessionId: "phone-1", title: "修一下告警", projectName: "new-api", cli: "Codex",
  });
  useResumeBindingStore.getState().clearBinding("phone-1");
  find.mockRestore();
});
it("opens the bot conversation in the main window", async () => {
  const { botService } = await import("@/services/botService");
  const openBot = await import("@/components/bots/openBotChat");
  const list = vi.spyOn(botService, "list").mockResolvedValue([
    { id: "b1", name: "B", chatId: "bot-b1", effectiveCwd: "/tmp" } as never,
  ]);
  const open = vi.spyOn(openBot, "openBotChat").mockImplementation(() => {});
  renderHook(useCCChanActions);
  await act(async () => handlers.get("ccchan:open-bot-chat")!({ payload: { botId: "b1" } }));
  await vi.waitFor(() => expect(open).toHaveBeenCalledWith(expect.objectContaining({ id: "b1" })));
  list.mockRestore();
  open.mockRestore();
});
it("pushes lastInputAt to the orb window through the session directory channel", async () => {
  vi.useFakeTimers();
  try {
    const { useTerminalInputActivityStore } = await import("@/stores/useTerminalInputActivityStore");
    const { useTerminalStatusStore } = await import("@/stores/useTerminalStatusStore");
    const { usePanesStore } = await import("@/stores");
    const { emitTo } = await import("@tauri-apps/api/event");
    useTerminalStatusStore.setState({
      statusMap: new Map([["s1", { sessionId: "s1", status: "idle", lastOutputAt: 0, updatedAt: 0 }]]),
    });
    const find = vi.spyOn(usePanesStore.getState(), "findTabBySessionAcrossLayouts")
      .mockReturnValue({
        tab: { id: "tab-1", title: "T" },
        panel: { id: "p" },
        layoutName: "L",
        tree: { type: "panel", id: "p", tabs: [], activeTabId: "tab-1" },
      } as never);
    useCCChanStore.setState({ settings: { ...DEFAULT_CCCHAN_SETTINGS, windowVisible: true } });
    const { unmount } = renderHook(useCCChanActions);
    vi.mocked(emitTo).mockClear();
    vi.mocked(emitTo).mockResolvedValue(undefined);
    useTerminalInputActivityStore.getState().recordInput("s1", "idle", 4242);
    await act(async () => { vi.advanceTimersByTime(400); });
    expect(emitTo).toHaveBeenCalledWith("ccchan", "ccchan:session-directory", {
      sessions: [expect.objectContaining({ sessionId: "s1", lastInputAt: 4242 })],
    });
    unmount();
    find.mockRestore();
    useTerminalInputActivityStore.getState().clearSession("s1");
  } finally {
    vi.useRealTimers();
  }
});
