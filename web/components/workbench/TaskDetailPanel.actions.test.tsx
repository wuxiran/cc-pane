import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { iso, makeSession, makeThread, T0 } from "@/test/utils/workbenchFixtures";
import type { TaskThread, ThreadTimelineEntry } from "@/types/workbench";
import { collapseTimeline, DEFAULT_PANEL, TaskDetailPanel, TIMELINE_ORDER_KEY } from "./TaskDetailPanel";

const resolvePaste = vi.hoisted(() => vi.fn());
vi.mock("@/components/panes/terminalClipboard", () => ({ resolveTerminalPastePayload: resolvePaste }));

function renderPanel(thread: TaskThread, extra: Record<string, unknown> = {}) {
  const handlers = {
    onRectChange: vi.fn(),
    onClose: vi.fn(),
    onTakeMeThere: vi.fn(),
    onSelectTask: vi.fn(),
    onMarkDone: vi.fn(),
    onReopen: vi.fn(),
    onRefreshDigest: vi.fn(),
    onRename: vi.fn(),
    onPopOut: vi.fn(),
    onSnooze: vi.fn(),
    onSend: vi.fn(() => true),
    ...extra,
  };
  render(
    <TooltipProvider>
      <TaskDetailPanel thread={thread} threads={[thread]} now={T0} rect={{ x: 200, y: 150, width: 360, height: 520 }} {...handlers} />
    </TooltipProvider>,
  );
  return handlers;
}

const entry = (minute: number, text: string, kind: ThreadTimelineEntry["kind"] = "step"): ThreadTimelineEntry => ({
  at: iso(T0 + minute * 60_000),
  kind,
  text,
  by: "user",
});

describe("TaskDetailPanel 操作", () => {
  beforeEach(() => {
    window.localStorage.removeItem(TIMELINE_ORDER_KEY);
    resolvePaste.mockReset();
  });

  it("底部主按钮直接弹出终端；按住 Alt 点则跳到窗格", () => {
    const thread = makeThread({ sessions: [makeSession({ alive: true })] });
    const handlers = renderPanel(thread);
    const button = screen.getByRole("button", { name: "弹出终端" });
    fireEvent.click(button);
    expect(handlers.onPopOut).toHaveBeenCalledWith(thread);
    fireEvent.click(button, { altKey: true });
    expect(handlers.onTakeMeThere).toHaveBeenCalledWith(thread);
    expect(handlers.onPopOut).toHaveBeenCalledTimes(1);
  });

  it("右下角日历：稍后提醒可选，已设时可取消", async () => {
    const user = userEvent.setup();
    const thread = makeThread({ snoozeUntil: new Date(Date.now() + 3 * 3_600_000).toISOString() });
    const handlers = renderPanel(thread);
    const trigger = screen.getByTestId("workbench-detail-snooze");
    expect(trigger).not.toBeDisabled();
    await user.click(trigger);
    await user.click(await screen.findByRole("menuitem", { name: "1 小时后" }));
    expect(handlers.onSnooze).toHaveBeenCalledWith(thread, "hour");
    await user.click(trigger);
    await user.click(await screen.findByRole("menuitem", { name: "取消稍后提醒" }));
    expect(handlers.onSnooze).toHaveBeenLastCalledWith(thread, null);
  });

  it("脉络默认最新在前，可切换且记住；相邻重复合成一行 ×N", () => {
    const thread = makeThread({
      timeline: [entry(1, "第一步"), entry(2, "接手了"), entry(3, "接手了"), entry(4, "接手了"), entry(5, "最后一步")],
    });
    renderPanel(thread);
    const rows = () => screen.getAllByRole("listitem").map((li) => li.textContent ?? "").filter((text) => text.includes("步") || text.includes("接手"));
    expect(rows()[0]).toContain("最后一步");
    expect(rows()[rows().length - 1]).toContain("第一步");
    expect(screen.getByTestId("timeline-repeat")).toHaveTextContent("×3");
    fireEvent.click(screen.getByTestId("timeline-order"));
    expect(rows()[0]).toContain("第一步");
    expect(window.localStorage.getItem(TIMELINE_ORDER_KEY)).toBe("oldest");
  });

  it("会话段：从第 0 轮开始的不显示「第 0 轮起」，切过的照常显示", () => {
    renderPanel(
      makeThread({
        sessions: [
          makeSession({ sessionId: "s0", alive: true, range: { from: "turn:0", to: null } }),
          makeSession({ sessionId: "s5", alive: false, range: { from: "turn:5", to: null } }),
        ],
      }),
    );
    expect(screen.queryByText(/第 0 轮起/)).not.toBeInTheDocument();
    expect(screen.getByText(/第 5 轮起/)).toBeInTheDocument();
  });

  it("collapseTimeline 只合并相邻且内容相同的", () => {
    const groups = collapseTimeline([entry(1, "a"), entry(2, "a"), entry(3, "b"), entry(4, "a")]);
    expect(groups.map((group) => [group.entry.text, group.count])).toEqual([["a", 2], ["b", 1], ["a", 1]]);
  });

  it("按住标题拖动能移动面板（拖过不进入改名）；双击标题栏回到默认位置", () => {
    const thread = makeThread({ title: "Drag me" });
    const handlers = renderPanel(thread);
    const title = screen.getByRole("button", { name: "点击改名" });
    fireEvent.pointerDown(title, { button: 0, clientX: 100, clientY: 100 });
    act(() => {
      window.dispatchEvent(new MouseEvent("pointermove", { clientX: 160, clientY: 130 }));
      window.dispatchEvent(new MouseEvent("pointerup"));
    });
    expect(handlers.onRectChange).toHaveBeenLastCalledWith(expect.objectContaining({ x: 260, y: 180 }));
    fireEvent.click(title);
    expect(screen.queryByDisplayValue("Drag me")).not.toBeInTheDocument();

    fireEvent.doubleClick(screen.getByTestId("workbench-detail-header"));
    expect(handlers.onRectChange).toHaveBeenLastCalledWith(expect.objectContaining({ x: DEFAULT_PANEL.x, y: DEFAULT_PANEL.y }));
  });

  it("焦点在面板任何地方粘贴都收进输入框：文字插入、复制的文件成附件", async () => {
    renderPanel(makeThread());
    const panel = screen.getByTestId("workbench-detail-panel");
    fireEvent.paste(panel, { clipboardData: { types: ["text/plain"], items: [], getData: () => "贴进来的字" } });
    expect(screen.getByRole("textbox", { name: "给这个任务发消息" })).toHaveValue("贴进来的字");

    resolvePaste.mockResolvedValue({ kind: "file", text: "/x/report.pdf", filePaths: ["/x/report.pdf"] });
    fireEvent.paste(panel, { clipboardData: { types: ["Files"], items: [{ kind: "file", type: "application/pdf" }], getData: () => "" } });
    await waitFor(() => expect(screen.getByText("report.pdf")).toBeInTheDocument());
  });

  it("改名输入框里的粘贴不被面板截走", () => {
    renderPanel(makeThread({ title: "T" }));
    fireEvent.click(screen.getByRole("button", { name: "点击改名" }));
    fireEvent.paste(screen.getByDisplayValue("T"), { clipboardData: { types: ["text/plain"], items: [], getData: () => "zzz" } });
    expect(screen.getByRole("textbox", { name: "给这个任务发消息" })).toHaveValue("");
  });
});
