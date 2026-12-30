import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { emitTo } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { NotifyPopupCard } from "@/services/notifyPopupService";

const submitToSession = vi.fn();
vi.mock("@/services/terminalService", () => ({
  terminalService: { submitToSession: (...args: unknown[]) => submitToSession(...args) },
}));

import NotifyPopupApp from "./NotifyPopupApp";

const handlers = new Map<string, (event: { payload: unknown }) => void>();

function makeCard(id: string, overrides: Partial<NotifyPopupCard> = {}): NotifyPopupCard {
  return {
    id,
    sessionId: `s-${id}`,
    category: "completed",
    kind: "turn_end",
    title: "✅ Completed",
    timestamp: Date.now(),
    ...overrides,
  };
}

async function renderWith(cards: NotifyPopupCard[]) {
  vi.mocked(invoke).mockImplementation(async (command: string) =>
    command === "get_notify_popup_cards" ? cards : undefined);
  render(<NotifyPopupApp />);
  await waitFor(() => expect(handlers.has("notify-popup:cards")).toBe(true));
}

function pushDirectory(sessions: Array<Record<string, unknown>>) {
  act(() => handlers.get("ccchan:session-directory")!({ payload: { sessions } }));
}

beforeEach(() => {
  handlers.clear();
  vi.mocked(invoke).mockReset();
  vi.mocked(emitTo).mockReset().mockResolvedValue(undefined);
  submitToSession.mockReset().mockResolvedValue(undefined);
  vi.mocked(getCurrentWebview().listen).mockImplementation(async (name, handler) => {
    handlers.set(name, handler as (event: { payload: unknown }) => void);
    return () => { handlers.delete(name); };
  });
});

describe("NotifyPopupApp", () => {
  it("挂载拉全量卡片并向主窗口要会话目录；标题用目录里的任务名", async () => {
    await renderWith([makeCard("a", { durationMs: 192_000 })]);
    await waitFor(() => expect(emitTo).toHaveBeenCalledWith("main", "notify-popup:request-directory"));
    expect(await screen.findByText(/任务完成 · s-a/)).toBeInTheDocument();

    pushDirectory([{ sessionId: "s-a", title: "修复登录", projectName: "cc-pane", cli: "Claude", viewed: false, inLayout: true }]);
    expect(screen.getByText("任务完成 · 修复登录")).toBeInTheDocument();
    expect(screen.getByText(/cc-pane · Claude · 耗时 3m12s/)).toBeInTheDocument();
  });

  it("推送的卡片列表覆盖当前显示，超过 4 张折叠成「还有 N 条」", async () => {
    await renderWith([]);
    const cards = ["1", "2", "3", "4", "5", "6"].map((id) => makeCard(id));
    act(() => handlers.get("notify-popup:cards")!({ payload: cards }));
    expect(screen.getAllByTestId(/^notification-card-/)).toHaveLength(4);
    expect(screen.getByText("还有 2 条")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "全部关闭" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("dismiss_notify_popup_card", { id: "6" }));
  });

  it("不在布局：只有「查看」；在布局：「弹出终端 / 去布局」替代「查看」，各发对应请求", async () => {
    await renderWith([makeCard("a")]);
    await screen.findByText(/任务完成/);
    // 不在布局里的会话不给「弹出终端 / 去布局」，保留「查看」
    expect(screen.queryByRole("button", { name: "弹出终端" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "去布局" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "查看" }));
    await waitFor(() => expect(emitTo).toHaveBeenCalledWith("main", "notify-popup:view", { sessionId: "s-a" }));

    pushDirectory([{ sessionId: "s-a", title: "T", viewed: false, inLayout: true, layoutName: "主布局", paneIndex: 3 }]);
    expect(screen.queryByRole("button", { name: "查看" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "弹出终端" }));
    await waitFor(() => expect(emitTo).toHaveBeenCalledWith("main", "notify-popup:pop-out", { sessionId: "s-a" }));

    const goToLayout = screen.getByRole("button", { name: "去布局" });
    expect(goToLayout).toHaveAttribute("title", "去布局：主布局 · 窗格 3");
    fireEvent.click(goToLayout);
    await waitFor(() => expect(emitTo).toHaveBeenCalledWith("main", "notify-popup:go-to-layout", { sessionId: "s-a" }));

    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("dismiss_notify_popup_card", { id: "a" }));
  });

  it("你的输入：标题改「任务完成 · 项目 (CLI)」，输入行快照后不随会话新输入变化", async () => {
    const card = makeCard("a", { durationMs: 23_000 });
    await renderWith([card]);
    await screen.findByText(/任务完成/);
    const turnStart = card.timestamp - 23_000;
    pushDirectory([{ sessionId: "s-a", title: "修复登录", projectName: "cc-pane", cli: "Claude", viewed: false, lastPrompt: "修一下登录页", lastPromptAt: turnStart + 100 }]);

    expect(screen.getByText("任务完成 · cc-pane (Claude)")).toBeInTheDocument();
    expect(screen.getByTestId("notification-last-prompt")).toHaveTextContent("你的输入：修一下登录页");
    expect(screen.getByText(/^耗时 23s · /)).toBeInTheDocument();

    pushDirectory([{ sessionId: "s-a", title: "修复登录", projectName: "cc-pane", cli: "Claude", viewed: false, lastPrompt: "下一句", lastPromptAt: card.timestamp + 5_000 }]);
    expect(screen.getByTestId("notification-last-prompt")).toHaveTextContent("你的输入：修一下登录页");
  });

  it("卡片还没输入时，之后某轮的输入不会被收成这张卡的输入", async () => {
    const card = makeCard("a", { durationMs: 10_000 });
    await renderWith([card]);
    await screen.findByText(/任务完成/);
    pushDirectory([{ sessionId: "s-a", title: "修复登录", projectName: "cc-pane", cli: "Codex", viewed: false, lastPrompt: "后来的", lastPromptAt: card.timestamp + 1_000 }]);
    expect(screen.queryByTestId("notification-last-prompt")).not.toBeInTheDocument();
  });

  it("拿不到输入（旧主窗口 / 其他 CLI）：不显示输入行，标题仍是任务标题", async () => {
    await renderWith([makeCard("a")]);
    await screen.findByText(/任务完成/);
    pushDirectory([{ sessionId: "s-a", title: "修复登录", projectName: "cc-pane", cli: "Codex", viewed: false }]);
    expect(screen.getByText("任务完成 · 修复登录")).toBeInTheDocument();
    expect(screen.queryByTestId("notification-last-prompt")).not.toBeInTheDocument();
  });

  it("完成卡也有回复框：提交走 submitToSession，随后显示已回传", async () => {
    await renderWith([makeCard("a")]);
    await screen.findByText(/任务完成/);
    // 会话不在目录（已不存活）时没有回复框
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    pushDirectory([{ sessionId: "s-a", title: "T", viewed: false }]);

    const input = screen.getByPlaceholderText("继续提问，Enter 发送…");
    fireEvent.change(input, { target: { value: "再加个测试" } });
    fireEvent.keyDown(input, { key: "Enter" });

    await waitFor(() => expect(submitToSession).toHaveBeenCalledWith("s-a", "再加个测试"));
    expect(await screen.findByText("已回传会话")).toBeInTheDocument();
  });

  it("等待输入卡沿用默认输入提示，失败卡标题显示失败", async () => {
    await renderWith([
      makeCard("w", { category: "waiting", kind: "waiting_input" }),
      makeCard("f", { category: "failed", kind: "error", body: "Error: rate_limit" }),
    ]);
    pushDirectory([
      { sessionId: "s-w", title: "W", viewed: false },
      { sessionId: "s-f", title: "F", viewed: false },
    ]);
    expect(await screen.findByText("等你输入 · W")).toBeInTheDocument();
    expect(screen.getByText("任务失败 · F")).toBeInTheDocument();
    expect(screen.getByText("Error: rate_limit")).toBeInTheDocument();
    expect(screen.getByPlaceholderText("输入回复，Enter 发送…")).toBeInTheDocument();
  });

  it("静音：行内选时长，按截止时间调用后端", async () => {
    await renderWith([makeCard("a")]);
    await screen.findByText(/任务完成/);
    fireEvent.click(screen.getByRole("button", { name: "静音" }));
    const before = Date.now();
    fireEvent.click(screen.getByRole("button", { name: "30 分钟" }));

    await waitFor(() => expect(invoke).toHaveBeenCalledWith("set_notification_mute", { until: expect.any(Number) }));
    const call = vi.mocked(invoke).mock.calls.find(([command]) => command === "set_notification_mute");
    const { until } = call![1] as { until: number };
    expect(until - before).toBeGreaterThanOrEqual(30 * 60_000);
    expect(until - before).toBeLessThan(31 * 60_000);
  });

  it("没有卡片时不显示静音入口", async () => {
    await renderWith([]);
    expect(screen.queryByRole("button", { name: "静音" })).not.toBeInTheDocument();
  });
});
