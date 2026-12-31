import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TerminalRowWithWorkspace } from "./workspaceTerminals";
import type { TaskBinding } from "@/types";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: "3rdParty", init: () => {} },
}));

const rows: TerminalRowWithWorkspace[] = [];
vi.mock("./workspaceTerminals", () => ({
  collectTerminalRows: () => rows,
  collectLayoutResumeIds: () => [],
  collectLayoutAgentChatTabs: () => [],
}));
const bindings: TaskBinding[] = [];
vi.mock("./useRecentTaskBindings", () => ({
  useRecentTaskBindings: () => bindings,
}));
vi.mock("./useAgentChatRowIndex", () => ({
  useAgentChatRowIndex: () => new Map(),
}));
vi.mock("@/services", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services")>()),
  historyService: { list: vi.fn(async () => []) },
}));
vi.mock("@/components/CliBrandIcon", () => ({
  default: () => <span />,
}));
vi.mock("@/hooks/useFirstPromptIndex", () => ({
  useFirstPromptIndex: () => new Map(),
}));
const focusTab = vi.fn();
vi.mock("@/hooks/useFocusTab", () => ({
  focusTab: (id: string) => focusTab(id),
}));

import TaskBoardView from "./TaskBoardView";
import { useTabAttentionStore } from "@/stores/useTabAttentionStore";
import { useStatusSinceStore } from "@/stores/useStatusSinceStore";
import { useDialogStore, usePanesStore, useWorkspacesStore } from "@/stores";

function row(
  tabId: string,
  status: TerminalRowWithWorkspace["status"],
  extra: Partial<TerminalRowWithWorkspace> = {},
): TerminalRowWithWorkspace {
  return {
    tabId,
    kind: "terminal",
    layoutId: "l1",
    title: `title-${tabId}`,
    firstPrompt: null,
    sessionTitle: null,
    titleRenamed: false,
    pinned: false,
    status,
    toolName: null,
    oscProgress: null,
    sessionCount: 1,
    projectName: "",
    engines: [],
    lastActivityAt: null,
    primarySessionId: `s-${tabId}`,
    workspaceId: null,
    projectPath: null,
    ...extra,
  };
}

describe("TaskBoardView", () => {
  afterEach(() => vi.restoreAllMocks());

  beforeEach(() => {
    rows.length = 0;
    bindings.length = 0;
    focusTab.mockClear();
    useTabAttentionStore.setState({ entries: {} });
    useStatusSinceStore.setState({ since: {} });
    useWorkspacesStore.setState({ workspaces: [] });
  });

  it("无任务时显示空态", () => {
    render(<TaskBoardView active />);
    expect(screen.getByText("sidebar:taskBoard.empty")).toBeInTheDocument();
  });

  it("显示恢复受阻原因，点击后选中受阻分屏", () => {
    rows.push(row("blocked", null, { restoreIssue: {
      terminalPaneId: "blocked-leaf", reason: "claim-conflict",
    } }));
    focusTab.mockReturnValue(true);
    const activate = vi.spyOn(usePanesStore.getState(), "setActiveTerminalPane").mockImplementation(() => {});
    render(<TaskBoardView active />);

    expect(screen.getByText("sidebar:taskBoard.kind.blocked")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /title-blocked/ })).toHaveAttribute(
      "title", expect.stringContaining("panes:restoreBlocked.claim-conflict"),
    );
    expect(screen.queryByRole("button", { name: "taskBoard.markViewedFor" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /title-blocked/ }));

    expect(focusTab).toHaveBeenCalledWith("blocked");
    expect(activate).toHaveBeenCalledWith("blocked", "blocked-leaf");
  });

  it("标签已消失时不会错误选中分屏", () => {
    rows.push(row("blocked", null, { restoreIssue: {
      terminalPaneId: "blocked-leaf", reason: "claim-conflict",
    } }));
    focusTab.mockReturnValue(false);
    const activate = vi.spyOn(usePanesStore.getState(), "setActiveTerminalPane").mockImplementation(() => {});
    render(<TaskBoardView active />);

    fireEvent.click(screen.getByRole("button", { name: /title-blocked/ }));

    expect(activate).not.toHaveBeenCalled();
  });

  it("按三段分组，已结束默认折叠，点击卡片聚焦标签", () => {
    rows.push(
      row("wait", "waitingInput", { firstPrompt: "修复登录", projectName: "cc-pane" }),
      row("run", "thinking"),
      row("old", "idle"),
    );

    render(<TaskBoardView active />);

    expect(screen.getByText("sidebar:taskBoard.needsYou")).toBeInTheDocument();
    expect(screen.getByText("修复登录")).toBeInTheDocument();
    expect(screen.getByText("cc-pane")).toBeInTheDocument();
    expect(screen.getByText("sidebar:taskBoard.kind.waiting")).toBeInTheDocument();
    expect(screen.getByText("title-run")).toBeInTheDocument();
    // 已结束折叠：标题在，卡片不在
    expect(screen.getByText("sidebar:taskBoard.settled")).toBeInTheDocument();
    expect(screen.queryByText("title-old")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: /taskBoard\.settled/ }));
    expect(screen.getByText("title-old")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /修复登录/ }));
    expect(focusTab).toHaveBeenCalledWith("wait");
  });

  it("跑完未看的任务进等你处理并标完成", () => {
    rows.push(row("fin", "idle"));
    useTabAttentionStore.setState({ entries: { fin: { reason: "completed", at: Date.now() } } });
    render(<TaskBoardView active />);
    expect(screen.getByText("sidebar:taskBoard.kind.done")).toBeInTheDocument();
    expect(screen.queryByText("sidebar:taskBoard.settled")).toBeNull();
  });

  it("点击完成卡片只聚焦会话，显式确认后才移到已结束", () => {
    rows.push(row("fin", "idle"));
    useTabAttentionStore.setState({ entries: { fin: { reason: "completed", at: 100 } } });
    render(<TaskBoardView active />);

    fireEvent.click(screen.getByRole("button", { name: /title-fin/ }));
    expect(focusTab).toHaveBeenCalledWith("fin");
    expect(useTabAttentionStore.getState().hasAttention("fin")).toBe(true);

    const acknowledge = screen.getByRole("button", { name: "taskBoard.markViewedFor" });
    expect(acknowledge.closest("[data-session-card]")).toBeNull();
    fireEvent.click(acknowledge);

    expect(focusTab).toHaveBeenCalledTimes(1);
    expect(useTabAttentionStore.getState().hasAttention("fin")).toBe(false);
    expect(screen.queryByText("sidebar:taskBoard.kind.done")).toBeNull();
    expect(screen.getByText("sidebar:taskBoard.settled")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /taskBoard\.settled/ }));
    expect(screen.getByText("title-fin")).toBeInTheDocument();
  });

  it("确认一个完成项不会清除其他会话的待查看标记", () => {
    rows.push(row("first", "idle"), row("second", "exited"));
    useTabAttentionStore.setState({ entries: {
      first: { reason: "completed", at: 100 },
      second: { reason: "completed", at: 200 },
    } });
    render(<TaskBoardView active />);
    fireEvent.click(screen.getAllByRole("button", { name: "taskBoard.markViewedFor" })[0]);
    expect(useTabAttentionStore.getState().hasAttention("first")).toBe(false);
    expect(useTabAttentionStore.getState().hasAttention("second")).toBe(true);
  });

  it("出错、等待输入和重新运行的会话没有完成确认按钮", () => {
    rows.push(row("error", "error"), row("waiting", "waitingInput"), row("run", "thinking"));
    useTabAttentionStore.setState({ entries: { run: { reason: "completed", at: 100 } } });
    render(<TaskBoardView active />);
    expect(screen.queryByRole("button", { name: "taskBoard.markViewedFor" })).toBeNull();
  });

  it("worker 折叠在 master 下，等你处理的 worker 把 master 留在等你处理并展开", () => {
    rows.push(
      row("master", "idle", { firstPrompt: "主控" }),
      row("w-wait", "waitingInput", { firstPrompt: "子任务等输入" }),
      row("w-run", "thinking", { firstPrompt: "子任务在跑" }),
      row("orphan", "idle", { firstPrompt: "无主任务" }),
    );
    const envelope = (extra: Record<string, unknown>) => ({ dispatchEnvelope: { version: 1, mode: "prompt", ...extra } });
    const binding = (id: string, sessionId: string, metadata: unknown): TaskBinding => ({
      id, title: id, role: "task", projectPath: "/repo", cliTool: "claude", status: "running", progress: 0,
      sortOrder: 0, sessionId, createdAt: "2026-12-03T00:00:00Z", updatedAt: "2026-12-03T00:00:00Z", metadata,
    });
    bindings.push(
      binding("b1", "s-w-wait", envelope({ parentTabId: "master" })),
      binding("b2", "s-w-run", envelope({ parentSessionId: "s-master" })),
      binding("b3", "s-orphan", envelope({ origin: "external" })),
    );

    const { container } = render(<TaskBoardView active />);

    // master 在等你处理（因为名下有 worker 等输入），worker 默认展开，不作为顶层行
    const master = container.querySelector('[data-task-master="master"]');
    expect(master).not.toBeNull();
    expect(master?.textContent).toContain("子任务等输入");
    expect(master?.textContent).toContain("子任务在跑");
    expect(container.querySelector('[data-needs-you="true"]')).not.toBeNull();
    // 收起后 worker 卡消失
    fireEvent.click(screen.getByRole("button", { name: /taskBoard\.workerCount/ }));
    expect(screen.queryByText("子任务等输入")).toBeNull();

    // 无父信息的派发进「直接派发」组（已结束段，默认折叠）
    fireEvent.click(screen.getByRole("button", { name: /taskBoard\.settled/ }));
    expect(screen.getByText("sidebar:taskBoard.directDispatch")).toBeInTheDocument();
    expect(screen.queryByText("无主任务")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /taskBoard\.directDispatch/ }));
    expect(screen.getByText("无主任务")).toBeInTheDocument();
  });

  it("非激活时不渲染", () => {
    rows.push(row("run", "thinking"));
    const { container } = render(<TaskBoardView active={false} />);
    expect(container).toBeEmptyDOMElement();
  });

  it("「新任务」主按钮打开启动器（空态也在）", () => {
    useDialogStore.setState({ launcherOpen: false, launcherContext: null });
    render(<TaskBoardView active />);
    fireEvent.click(screen.getByRole("button", { name: /taskBoard\.newTask$/ }));
    expect(useDialogStore.getState().launcherOpen).toBe(true);
    expect(screen.getByRole("button", { name: "taskBoard.newTaskChoose" })).toBeInTheDocument();
  });
});
