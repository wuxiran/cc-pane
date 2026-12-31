// 标签关闭 / 重开时停下 / 恢复定时：走真实 store 的各个关闭出口。
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { closeTabById } from "@/hooks/orchestratorCloseTab";
import { collectTerminalLeaves, createPanel } from "@/lib/paneTree";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import { makeTabSchedule } from "@/test/utils/tabSchedule";
import type { LayoutEntry, Panel, Tab } from "@/types";
import { liveGuardContext, planTabDestroy } from "./destroyPipeline";
import { TAB_LIFECYCLE } from "./registry";
import type { GuardContext } from "./registry";
import { noteChatStarted } from "./tabScheduleLifecycle";

function makeTab(id: string, overrides: Partial<Tab> = {}): Tab {
  return {
    id, title: id, contentType: "terminal", projectId: "p", projectPath: `/tmp/${id}`, sessionId: null,
    terminalRootPane: { type: "leaf", id: `${id}-leaf`, sessionId: null }, activeTerminalPaneId: `${id}-leaf`,
    ...overrides,
  } as Tab;
}
const chatTab = (id: string) => makeTab(id, { contentType: "agent-chat", terminalRootPane: undefined });

function layout(id: string, tabs: Tab[], kind: LayoutEntry["kind"] = "normal"): LayoutEntry {
  const rootPane = createPanel(tabs[0]) as Panel;
  rootPane.tabs.push(...tabs.slice(1));
  return { id, name: id, kind, rootPane, activePaneId: rootPane.id };
}

function setLayouts(...layouts: LayoutEntry[]): string {
  usePanesStore.setState({
    layouts, currentLayoutId: layouts[0].id, rootPane: layouts[0].rootPane, activePaneId: layouts[0].activePaneId,
    closedTabs: [], poppedOutTabs: new Set<string>(),
  });
  return layouts[0].activePaneId;
}

const calls = (cmd: string) => vi.mocked(invoke).mock.calls.filter(([name]) => name === cmd).map(([, args]) => args);
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
const close = usePanesStore.getState().removeTabsInternal;

beforeEach(() => {
  vi.mocked(invoke).mockReset().mockResolvedValue(undefined);
  useTabSchedulesStore.setState({ schedules: [] });
  useAgentChatStore.setState({ chats: {} });
});

describe("scheduled 关闭确认项", () => {
  const schedule = makeTabSchedule({ tabId: "t1" });
  const ctx: GuardContext = {
    statusOf: () => null, isPoppedOut: () => false,
    activeSchedulesOf: (tabId) => tabId === "t1" ? [schedule] : [],
  };

  it.each([
    ["agent 终端", makeTab("t1", { cliTool: "claude" })],
    ["纯 shell", makeTab("t1", { cliTool: "none" })],
    ["Agent 对话", chatTab("t1")],
  ])("%s 有还会触发的定时：拦下并带上那条定时", (_name, tab) => {
    expect(TAB_LIFECYCLE[tab.contentType].closeGuards(tab, ctx)).toEqual([{ kind: "scheduled", tabId: "t1", tabTitle: "t1", schedule }]);
    expect(TAB_LIFECYCLE[tab.contentType].closeGuards({ ...tab, id: "t2" }, ctx)).toEqual([]);
  });

  it("自动化路径不弹框", () => {
    expect(planTabDestroy([makeTab("t1")], "mcp-close", ctx).guards).toEqual([]);
    expect(planTabDestroy([makeTab("t1")], "close-pane", ctx).guards).toHaveLength(1);
  });

  it("liveGuardContext 只给还会触发的，暂停的不拦", () => {
    useTabSchedulesStore.setState({ schedules: [schedule, makeTabSchedule({ id: "paused", tabId: "t1", active: false })] });
    expect(liveGuardContext().activeSchedulesOf!("t1").map((item) => item.id)).toEqual(["ts-1"]);
  });
});

describe("关闭 → tab_schedule_tabs_closed", () => {
  it("关终端和对话标签一次报齐，其它类型不报", async () => {
    setLayouts(layout("l1", [makeTab("t1"), chatTab("c1"), makeTab("e1", { contentType: "editor" }), makeTab("t2")]));
    close(["t1", "c1", "e1"], "batch-close");
    await flush();
    expect(calls("tab_schedule_tabs_closed")).toEqual([{ tabIds: ["t1", "c1"] }]);
  });

  it("快照覆盖不算关闭", async () => {
    setLayouts(layout("l1", [makeTab("t1"), makeTab("t2")]));
    close(["t1"], "snapshot-apply");
    await flush();
    expect(calls("tab_schedule_tabs_closed")).toEqual([]);
  });

  it("别处还有同一个标签的副本时不报", async () => {
    setLayouts(layout("l1", [makeTab("t1"), makeTab("t2")]), layout("l2", [makeTab("t1", { pinned: true })]));
    close(["t1"], "user-close");
    await flush();
    expect(calls("tab_schedule_tabs_closed")).toEqual([]);
  });

  it("后端杀会话与删除布局同样报；星标布局里还留着的不报", async () => {
    setLayouts(
      layout("l1", [makeTab("killed", { terminalRootPane: { type: "leaf", id: "k", sessionId: "s-killed" } }), makeTab("t2")]),
      layout("l2", [makeTab("gone"), makeTab("mirrored")]),
      layout("star", [makeTab("mirrored")], "starred"),
    );
    usePanesStore.getState().closeTabBySessionId("s-killed");
    usePanesStore.getState().deleteLayout("l2");
    await flush();
    expect(calls("tab_schedule_tabs_closed")).toEqual([{ tabIds: ["killed"] }, { tabIds: ["gone"] }]);
  });

  it("MCP close_tab 回包列出停下的定时，没有就不带字段", () => {
    setLayouts(layout("l1", [makeTab("t1"), makeTab("t2"), makeTab("t3")]));
    useTabSchedulesStore.setState({ schedules: [
      makeTabSchedule({ tabId: "t1", prompt: "继续" }),
      makeTabSchedule({ id: "paused", tabId: "t1", active: false }),
    ] });
    expect(closeTabById("t1")).toMatchObject({ closed: true, stoppedSchedules: [{ id: "ts-1", prompt: "继续" }] });
    expect(closeTabById("t2")).not.toHaveProperty("stoppedSchedules");
  });
});

describe("重开 → tab_schedule_tab_reopened", () => {
  it("撤销关闭：旧 id 改绑到新 id，且排在关闭之后", async () => {
    const paneId = setLayouts(layout("l1", [makeTab("t1"), makeTab("t2")]));
    let finishClose!: () => void;
    vi.mocked(invoke).mockImplementation((cmd) =>
      cmd === "tab_schedule_tabs_closed" ? new Promise<void>((resolve) => { finishClose = resolve; }) : Promise.resolve());
    close(["t1"], "user-close");
    usePanesStore.getState().reopenClosedTab(paneId);
    await flush();
    expect(calls("tab_schedule_tab_reopened")).toEqual([]);
    finishClose();
    await flush();
    const reopened = (usePanesStore.getState().rootPane as Panel).tabs.find((tab) => tab.projectPath === "/tmp/t1")!;
    expect(reopened.id).not.toBe("t1");
    expect(calls("tab_schedule_tab_reopened")).toEqual([{ oldTabId: "t1", newTabId: reopened.id }]);
  });

  it("定时指定了分屏的某一格：只关那一格不算关标签；整个标签撤销关闭后那一格的 id 不变", async () => {
    const leaf = (id: string) => ({ type: "leaf" as const, id, sessionId: null });
    const split = (id: string) => makeTab(id, { activeTerminalPaneId: `${id}-b`, terminalRootPane: {
      type: "split", id: `${id}-s`, direction: "horizontal", sizes: [50, 50], children: [leaf(`${id}-a`), leaf(`${id}-b`)],
    } });
    const paneId = setLayouts(layout("l1", [split("t1"), split("t2"), makeTab("t3")]));
    useTabSchedulesStore.setState({ schedules: [makeTabSchedule({ tabId: "t1", paneId: "t1-b" })] });
    usePanesStore.getState().removeTerminalLeafInternal("t2", "t2-a", "user-close");
    await flush();
    expect(calls("tab_schedule_tabs_closed")).toEqual([]);

    close(["t1"], "user-close");
    usePanesStore.getState().reopenClosedTab(paneId);
    const reopened = (usePanesStore.getState().rootPane as Panel).tabs.find((tab) => tab.projectPath === "/tmp/t1")!;
    expect(collectTerminalLeaves(reopened.terminalRootPane).map((item) => item.id)).toEqual(["t1-a", "t1-b"]);
    expect(["t1-a", "t1-b"]).toContain(reopened.activeTerminalPaneId);
  });

  it("用同一个 id 重开对话（Bot 对话）就恢复它的定时；新对话不发", async () => {
    setLayouts(layout("l1", [makeTab("t2")]));
    usePanesStore.getState().openAgentChat("/repo", { tabId: "bot-1" });
    usePanesStore.getState().openAgentChat("/repo");
    await flush();
    expect(calls("tab_schedule_tab_reopened")).toEqual([{ oldTabId: "bot-1", newTabId: "bot-1" }]);
  });

  it("从历史续上刚关掉的对话：按 ACP 会话号找回旧标签的定时", async () => {
    setLayouts(layout("l1", [chatTab("c1"), makeTab("t2")]));
    useAgentChatStore.getState().setSnapshot("c1", { chatId: "c1", engineId: "claude", phase: "ready", acpSessionId: "acp-1" });
    close(["c1"], "user-close");
    noteChatStarted("c-new", "acp-1");
    noteChatStarted("c-x", "acp-other");
    await flush();
    expect(calls("tab_schedule_tab_reopened")).toEqual([
      { oldTabId: "c-new", newTabId: "c-new" }, { oldTabId: "c1", newTabId: "c-new" }, { oldTabId: "c-x", newTabId: "c-x" },
    ]);
  });

  it("重启过应用：靠定时里记下的会话号找回，还开着的标签不抢", async () => {
    useTabSchedulesStore.setState({ schedules: [
      makeTabSchedule({ id: "a", tabId: "old", tabKind: "agentChat", sessionId: "acp-2", closedAt: "2026-12-01T00:00:00Z", active: false }),
      makeTabSchedule({ id: "b", tabId: "open", tabKind: "agentChat", sessionId: "acp-2" }),
    ] });
    noteChatStarted("c-new", "acp-2");
    await flush();
    expect(calls("tab_schedule_tab_reopened")).toEqual([
      { oldTabId: "c-new", newTabId: "c-new" }, { oldTabId: "old", newTabId: "c-new" },
    ]);
  });

  it("手机上结束过、标签还开着的对话：在原标签重新启动就恢复，续不续上下文都一样", async () => {
    noteChatStarted("c1");
    noteChatStarted("c2", "acp-9");
    await flush();
    expect(calls("tab_schedule_tab_reopened")).toEqual([
      { oldTabId: "c1", newTabId: "c1" }, { oldTabId: "c2", newTabId: "c2" },
    ]);
  });
});
