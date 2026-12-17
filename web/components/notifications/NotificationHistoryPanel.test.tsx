import "@/i18n";
import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import {
  useNotificationStore,
  type NotificationRecord,
} from "@/stores/useNotificationStore";
import NotificationCard from "./NotificationCard";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import NotificationHistoryPanel from "./NotificationHistoryPanel";
import { useNotificationPanelStore } from "@/stores/useNotificationPanelStore";
import { useSessionPromptStore } from "@/stores/useSessionPromptStore";

describe("NotificationHistoryPanel a11y", () => {
  afterEach(() => {
    useNotificationStore.setState({
      notifications: [],
      activeToastIds: [],
      historyOpen: false,
    });
  });

  it("面板根带稳定 id，供铃铛 aria-controls 引用", () => {
    useNotificationStore.setState({ notifications: [] });
    render(
      <TooltipProvider>
        <NotificationHistoryPanel />
      </TooltipProvider>,
    );

    expect(screen.getByTestId("notification-history-panel")).toHaveAttribute(
      "id",
      "notification-history-panel",
    );
  });

  it("过滤器按钮带 aria-pressed 并随选中联动", () => {
    useNotificationStore.setState({ notifications: [] });
    render(
      <TooltipProvider>
        <NotificationHistoryPanel />
      </TooltipProvider>,
    );

    const all = screen.getByRole("button", { name: "全部" });
    const errors = screen.getByRole("button", { name: "错误" });
    expect(all).toHaveAttribute("aria-pressed", "true");
    expect(errors).toHaveAttribute("aria-pressed", "false");

    fireEvent.click(errors);
    expect(all).toHaveAttribute("aria-pressed", "false");
    expect(errors).toHaveAttribute("aria-pressed", "true");
  });
});

describe("NotificationCard a11y", () => {
  it("展开/收起按钮带 aria-expanded 并随状态联动", () => {
    const record: NotificationRecord = {
      id: "n1",
      kind: "turn_end",
      title: "任务完成",
      // 超过 EXPANDABLE_BODY_LENGTH（84）才渲染展开按钮
      body: "这是一段足够长的通知正文，用来触发展开全文按钮的出现。".repeat(4),
      timestamp: Date.now(),
      read: false,
    };
    render(
      <TooltipProvider>
        <NotificationCard record={record} onDismiss={() => {}} />
      </TooltipProvider>,
    );

    const expandToggle = screen.getByRole("button", { name: "展开全文" });
    expect(expandToggle).toHaveAttribute("aria-expanded", "false");

    fireEvent.click(expandToggle);
    expect(screen.getByRole("button", { name: "收起" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
  });
});

describe("NotificationHistoryPanel 内容", () => {
  const note = (id: string, overrides: Partial<NotificationRecord>): NotificationRecord => ({
    id, kind: "turn_end", title: "t", timestamp: Date.now(), read: false, ...overrides,
  });
  const renderPanel = () =>
    render(<TooltipProvider><NotificationHistoryPanel /></TooltipProvider>);

  afterEach(() => {
    useNotificationStore.setState({ notifications: [] });
    useTerminalStatusStore.setState({ statusMap: new Map() });
  });

  it("同一会话合成一行，其余可展开；占位英文不显示", () => {
    useNotificationStore.setState({
      notifications: [
        note("1", { sessionId: "s1", body: "改好了登录页" }),
        note("2", { sessionId: "s2", kind: "waiting_input", body: "Terminal is waiting for input confirmation" }),
        note("3", { sessionId: "s1", kind: "error", body: "Error: rate_limit" }),
      ],
    });
    renderPanel();
    expect(screen.getAllByTestId("notification-history-group")).toHaveLength(2);
    expect(screen.getByText(/改好了登录页/)).toBeInTheDocument();
    expect(screen.queryByText(/Terminal is waiting/)).not.toBeInTheDocument();
    expect(screen.queryByText(/rate_limit/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "同会话还有 1 条" }));
    expect(screen.getByText(/rate_limit/)).toBeInTheDocument();
  });

  it("正在等的会话列在「需要你」并写出原话，下面不再重复", () => {
    useNotificationStore.setState({
      notifications: [note("1", { sessionId: "s1", kind: "waiting_input", body: "Update available · 1 → 2" })],
    });
    useTerminalStatusStore.setState({
      statusMap: new Map([["s1", { sessionId: "s1", status: "waitingInput", lastOutputAt: 1, updatedAt: 1 }]]),
    });
    renderPanel();
    expect(screen.getByTestId("notification-pending-item")).toHaveTextContent("Update available · 1 → 2");
    expect(screen.queryAllByTestId("notification-history-group")).toHaveLength(0);
  });

  it("在别处做完、还没看的会话列在「任务完成」；点 × 收掉", () => {
    useSessionPromptStore.setState({ unseen: { s9: "done" }, prompts: { s9: "出个excel" } });
    useTerminalStatusStore.setState({
      statusMap: new Map([["s9", { sessionId: "s9", status: "idle", lastOutputAt: 1, updatedAt: 1 }]]),
    });
    render(
      <TooltipProvider>
        <NotificationHistoryPanel />
      </TooltipProvider>,
    );
    const item = screen.getByTestId("notification-done-item");
    expect(item).toHaveTextContent("完成");
    expect(item).toHaveTextContent("你：出个excel");
    fireEvent.click(screen.getByRole("button", { name: "已看过" }));
    expect(screen.queryByTestId("notification-done")).toBeNull();
    useSessionPromptStore.setState({ unseen: {}, prompts: {} });
  });

  it("固定按钮切换状态并记住", () => {
    render(
      <TooltipProvider>
        <NotificationHistoryPanel />
      </TooltipProvider>,
    );
    const pin = screen.getByTestId("notification-pin");
    expect(pin).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(pin);
    expect(useNotificationPanelStore.getState().pinned).toBe(true);
    expect(screen.getByTestId("notification-pin")).toHaveAttribute("aria-pressed", "true");
    useNotificationPanelStore.setState({ pinned: false });
  });
});
