import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "@/i18n";
import { createPanel } from "@/lib/paneTree";
import { agentChatService } from "@/services/agentChatService";
import { tabScheduleService } from "@/services/tabScheduleService";
import { terminalService } from "@/services/terminalService";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import { makeTabSchedule } from "@/test/utils/tabSchedule";
import type { LayoutEntry, Panel, Tab, TerminalPaneLeaf, TerminalStatusType } from "@/types";
import type { TabScheduleFire } from "@/types/tabSchedule";
import { runTabScheduleFire } from "./tabScheduleRunner";

let seq = 0;
/** 会话 id 每个用例都不同：运行器会记住刚发过的会话。 */
let sid = "";
const submit = vi.spyOn(terminalService, "submitToSession");
const statuses = vi.spyOn(terminalService, "getAllStatus");
const report = vi.spyOn(tabScheduleService, "report");
const prompt = vi.spyOn(agentChatService, "prompt");
const getChat = vi.spyOn(agentChatService, "get");

const leaf = (id: string, sessionId: string | null, extra: Partial<TerminalPaneLeaf> = {}): TerminalPaneLeaf => ({ type: "leaf", id, sessionId, ...extra });

function terminalTab(root: Tab["terminalRootPane"], overrides: Partial<Tab> = {}): Tab {
  return { id: "tab-1", title: "T", contentType: "terminal", projectId: "p", projectPath: "/repo", sessionId: null, cliTool: "claude", terminalRootPane: root, ...overrides } as Tab;
}
const chatTab = { id: "tab-1", title: "C", contentType: "agent-chat", projectId: "", projectPath: "/repo", sessionId: null } as Tab;

/** 标签放在非当前布局里：投递必须找遍所有布局。 */
function openInHiddenLayout(tab: Tab | null) {
  const entry = (id: string, item?: Tab): LayoutEntry => {
    const rootPane = createPanel(item) as Panel;
    return { id, name: id, kind: "normal", rootPane, activePaneId: rootPane.id };
  };
  const current = entry("cur");
  usePanesStore.setState({
    layouts: tab ? [current, entry("hidden", tab)] : [current],
    currentLayoutId: "cur", rootPane: current.rootPane, activePaneId: current.activePaneId,
  });
}
function live(entries: Record<string, TerminalStatusType>) {
  statuses.mockResolvedValue(Object.entries(entries).map(([sessionId, status]) => ({ sessionId, status, lastOutputAt: 0, updatedAt: 0 })));
}
function fire(overrides: Partial<TabScheduleFire> = {}): TabScheduleFire {
  return { runId: "run-1", scheduleId: "ts-1", tabId: "tab-1", paneId: null, tabKind: "terminal", prompt: "check CI", ...overrides };
}
function expectReport(status: string, sessionId?: string | null) {
  expect(report).toHaveBeenCalledTimes(1);
  expect(report).toHaveBeenCalledWith("run-1", status, sessionId, status === "failed" ? expect.any(String) : undefined);
}

beforeEach(() => {
  sid = `s-${++seq}`;
  vi.clearAllMocks();
  submit.mockResolvedValue(undefined);
  report.mockResolvedValue(undefined);
  prompt.mockResolvedValue(undefined);
  getChat.mockResolvedValue(null);
  useAgentChatStore.setState({ chats: {} });
  useTabSchedulesStore.setState({ schedules: [] });
});
afterEach(() => vi.useRealTimers());

describe("终端标签", () => {
  it("空闲：发进会话并回报 sent（非当前布局、只剩 savedSessionId 也行）", async () => {
    openInHiddenLayout(terminalTab(leaf("a", null, { savedSessionId: sid })));
    live({ [sid]: "idle" });
    await runTabScheduleFire(fire());
    expect(submit).toHaveBeenCalledWith(sid, "check CI");
    expectReport("sent", sid);
  });

  it.each<TerminalStatusType>(["thinking", "toolRunning", "waitingInput", "initializing"])("%s：回报 busy，不发送", async (status) => {
    openInHiddenLayout(terminalTab(leaf("a", sid)));
    live({ [sid]: status });
    await runTabScheduleFire(fire());
    expect(submit).not.toHaveBeenCalled();
    expectReport("busy", sid);
  });

  it("同时到点的两条不会叠着发给同一个 agent；普通 shell 可以连着执行", async () => {
    openInHiddenLayout(terminalTab(leaf("a", sid)));
    live({ [sid]: "idle" });
    expect((await Promise.all([runTabScheduleFire(fire()), runTabScheduleFire(fire({ runId: "run-2" }))])).map((r) => r.status)).toEqual(["sent", "busy"]);
    const shell = `${sid}-shell`;
    openInHiddenLayout(terminalTab(leaf("a", shell), { cliTool: "none" }));
    live({ [shell]: "idle" });
    expect((await Promise.all([runTabScheduleFire(fire()), runTabScheduleFire(fire())])).map((r) => r.status)).toEqual(["sent", "sent"]);
  });

  it("分屏：只发给指定的格，它关了就 failed；没指定时 agent 的定时不会敲进活动的 shell", async () => {
    const shell = `${sid}-shell`;
    openInHiddenLayout(terminalTab({
      type: "split", id: "sp", direction: "horizontal", sizes: [50, 50],
      children: [leaf("sh", shell, { cliTool: "none" }), leaf("ag", sid, { cliTool: "claude" })],
    }, { activeTerminalPaneId: "sh" }));
    live({ [shell]: "idle", [sid]: "idle" });
    useTabSchedulesStore.setState({ schedules: [makeTabSchedule({ cliTool: "claude" })] });
    await runTabScheduleFire(fire({ paneId: "sh" }));
    expect(submit).toHaveBeenLastCalledWith(shell, "check CI");
    submit.mockClear();
    report.mockClear();
    await runTabScheduleFire(fire({ paneId: "closed-pane" }));
    expect(submit).not.toHaveBeenCalled();
    expectReport("failed", undefined);
    await runTabScheduleFire(fire());
    expect(submit).toHaveBeenLastCalledWith(sid, "check CI");
  });

  it("标签没打开 / 会话没在运行 / 发送抛错：failed 带说明，各报一次", async () => {
    openInHiddenLayout(null);
    await runTabScheduleFire(fire());
    expectReport("failed", undefined);

    report.mockClear();
    openInHiddenLayout(terminalTab(leaf("a", sid)));
    live({});
    await runTabScheduleFire(fire());
    expectReport("failed", undefined);
    expect(submit).not.toHaveBeenCalled();

    report.mockClear();
    live({ [sid]: "idle" });
    submit.mockRejectedValueOnce(new Error("pipe closed"));
    await runTabScheduleFire(fire());
    expect(report).toHaveBeenCalledTimes(1);
    expect(report).toHaveBeenCalledWith("run-1", "failed", undefined, "pipe closed");
  });

  it("终端正在恢复：等会话起来再发", async () => {
    vi.useFakeTimers();
    openInHiddenLayout(terminalTab(leaf("a", null, { restoring: true })));
    live({ [sid]: "idle" });
    const running = runTabScheduleFire(fire());
    await vi.advanceTimersByTimeAsync(1_500);
    expect(report).not.toHaveBeenCalled();
    openInHiddenLayout(terminalTab(leaf("a", sid)));
    await vi.advanceTimersByTimeAsync(1_500);
    await running;
    expectReport("sent", sid);
  });
});

describe("Agent 对话标签", () => {
  const chatFire = fire({ tabKind: "agentChat" });
  const ready = { chatId: "tab-1", engineId: "claude", phase: "ready" as const, acpSessionId: "acp-1" };
  const store = () => useAgentChatStore.getState();
  beforeEach(() => openInHiddenLayout(chatTab));

  it("空闲：当普通用户消息发出，出现在对话里", async () => {
    store().setSnapshot("tab-1", ready);
    await runTabScheduleFire(chatFire);
    expect(prompt).toHaveBeenCalledWith("tab-1", [{ type: "text", text: "check CI" }]);
    expect(store().chats["tab-1"].items).toEqual([expect.objectContaining({ type: "user", text: "check CI" })]);
    expectReport("sent", "acp-1");
  });

  it("标签还没显示过但进程活着：先向后端对账再发", async () => {
    getChat.mockResolvedValue(ready);
    await runTabScheduleFire(chatFire);
    expect(prompt).toHaveBeenCalledTimes(1);
    expectReport("sent", "acp-1");
  });

  it("正在生成 / 等审批：busy，绝不拿这句话去回答", async () => {
    store().setSnapshot("tab-1", { ...ready, phase: "generating" });
    await runTabScheduleFire(chatFire);
    expectReport("busy", "acp-1");

    report.mockClear();
    store().setSnapshot("tab-1", ready);
    store().enqueuePermission("tab-1", { requestKey: "k", options: [], toolCall: {} } as never);
    await runTabScheduleFire(chatFire);
    expectReport("busy", "acp-1");
    expect(prompt).not.toHaveBeenCalled();
  });

  it("桌面上没有标签（手机开的对话）但后端活着：直接发，不建半截画面状态；紧接着的一条算忙", async () => {
    openInHiddenLayout(null);
    const id = `phone-${sid}`;
    getChat.mockResolvedValue({ ...ready, chatId: id });
    await runTabScheduleFire({ ...chatFire, tabId: id });
    expect(prompt).toHaveBeenCalledWith(id, [{ type: "text", text: "check CI" }]);
    expect(store().chats[id]).toBeUndefined();
    expectReport("sent", "acp-1");
    report.mockClear();
    await runTabScheduleFire({ ...chatFire, tabId: id });
    expectReport("busy", "acp-1");
    expect(prompt).toHaveBeenCalledTimes(1);
  });

  it("没有标签：回合在跑（含等审批）报 busy；后端没有它或已退出报 failed", async () => {
    openInHiddenLayout(null);
    for (const [snapshot, status, session] of [
      [{ ...ready, phase: "generating" as const }, "busy", "acp-1"],
      [null, "failed", undefined],
      [{ ...ready, phase: "exited" as const }, "failed", undefined],
    ] as const) {
      report.mockClear();
      getChat.mockResolvedValue(snapshot);
      await runTabScheduleFire({ ...chatFire, tabId: `phone-${sid}` });
      expectReport(status, session);
    }
    expect(prompt).not.toHaveBeenCalled();
  });

  it("没在运行 / 已退出 / 发送被拒：failed", async () => {
    await runTabScheduleFire(chatFire);
    expectReport("failed", undefined);
    report.mockClear();
    store().setSnapshot("tab-1", { ...ready, phase: "exited" });
    await runTabScheduleFire(chatFire);
    expectReport("failed", undefined);
    report.mockClear();
    store().setSnapshot("tab-1", ready);
    prompt.mockRejectedValueOnce(new Error("rejected"));
    await runTabScheduleFire(chatFire);
    expect(report).toHaveBeenCalledWith("run-1", "failed", undefined, "rejected");
    expect(report).toHaveBeenCalledTimes(1);
  });
});
