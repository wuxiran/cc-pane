import "@/i18n";
import { useEffect } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useRightDockStore } from "@/stores/useRightDockStore";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import {
  createDefaultModulePreferences,
  useModulePrefsStore,
} from "@/stores/useModulePrefsStore";
import { useWorkspacesStore } from "@/stores/useWorkspacesStore";
import { useAiPanelStore } from "@/stores/useAiPanelStore";
import { useOrchestratorStore } from "@/stores/useOrchestratorStore";
import { useSshRemoteFilesStore } from "@/stores/useSshRemoteFilesStore";
import { useDockChatStore } from "@/stores/useDockChatStore";
import type { OpenTerminalOptions, Workspace } from "@/types";
import RightDock from "./RightDock";
import { takePendingDraft } from "@/components/agentchat/pendingDraft";
import { useSettingsStore } from "@/stores/useSettingsStore";

vi.mock("@/components/sidebar/ExplorerGitSection", () => ({
  default: ({
    selectedProjectId,
    onSelectedProjectSummaryChange,
    onAskReview,
  }: {
    selectedProjectId: string | null;
    onAskReview?: (project: { id: string; path: string }, name: string) => void;
    onSelectedProjectSummaryChange?: (summary: {
      kind: "git";
      branch: string;
      changeCount: number;
    }) => void;
  }) => {
    useEffect(() => {
      onSelectedProjectSummaryChange?.({
        kind: "git",
        branch: "feature/rightdock",
        changeCount: 3,
      });
    }, [onSelectedProjectSummaryChange]);
    return (
      <div data-testid="right-dock-git">
        {selectedProjectId}
        <button type="button" data-testid="git-group-review" onClick={() => onAskReview?.({ id: "project-2", path: "/workspace/beta" }, "Beta")} />
      </div>
    );
  },
}));

vi.mock("@/components/sidebar/ExplorerFilesSection", () => ({
  default: ({ selectedProjectId }: { selectedProjectId: string | null }) => (
    <div data-testid="right-dock-files">{selectedProjectId}</div>
  ),
}));

vi.mock("@/components/devices/DevicesView", () => ({
  default: ({ onOpenTerminal }: { onOpenTerminal: (options: OpenTerminalOptions) => void }) => (
    <button
      type="button"
      data-testid="right-dock-ssh"
      onClick={() => onOpenTerminal({ path: "ssh://host/project" } as OpenTerminalOptions)}
    >
      SSH
    </button>
  ),
}));

vi.mock("./SshRemoteFilesView", () => ({
  default: () => <div data-testid="right-dock-ssh-files">Remote files</div>,
}));

vi.mock("@/components/aipanel/AiPanelView", () => ({
  default: () => <div data-testid="right-dock-ai-panel">AI Panel</div>,
}));

vi.mock("./SessionHistoryView", () => ({
  default: ({ project }: { project: { id: string } | null }) => (
    <div data-testid="right-dock-session-history">{project?.id}</div>
  ),
}));

vi.mock("@/components/agentchat/AgentChatTabContent", () => ({
  default: ({ tab }: { tab: { id: string; projectPath: string } }) => (
    <div data-testid="right-dock-chat-body">{tab.projectPath}</div>
  ),
}));

vi.mock("@/components/sidebar/OrchestratorView", () => ({
  default: ({ compact }: { compact?: boolean }) => (
    <div data-testid="right-dock-orchestration">{compact ? "compact orchestration" : "orchestration"}</div>
  ),
}));

vi.mock("@/components/workbench/WorkbenchView", () => ({
  default: ({ compact, onShowOverview }: { compact?: boolean; onShowOverview?: () => void }) => (
    <div data-testid="right-dock-workbench-view">
      {compact ? "compact" : "wide"}
      {onShowOverview ? " overview" : ""}
    </div>
  ),
}));

const workspace: Workspace = {
  id: "workspace-1",
  name: "Workspace One",
  createdAt: "2026-07-24T00:00:00Z",
  projects: [
    { id: "project-1", path: "/workspace/alpha", alias: "Alpha" },
    { id: "project-2", path: "/workspace/beta", alias: "Beta" },
  ],
};

function renderDock(onOpenTerminal = vi.fn()) {
  return render(
    <TooltipProvider>
      <RightDock onOpenTerminal={onOpenTerminal} />
    </TooltipProvider>,
  );
}

describe("RightDock", () => {
  beforeEach(() => {
    localStorage.clear();
    useRightDockStore.setState({ visible: true, activeView: "git", width: 340 });
    useActivityBarStore.setState({
      activeView: "explorer",
      sidebarVisible: true,
      appViewMode: "panes",
      orchestrationOverlayOpen: false,
    });
    useModulePrefsStore.setState({ preferences: createDefaultModulePreferences() });
    useAiPanelStore.setState({ panels: [], activePanelId: null, unreadPanelIds: [] });
    useOrchestratorStore.setState({ bindings: [] });
    useSshRemoteFilesStore.getState().clear();
    useDockChatStore.setState({ chats: [], activeId: null, historyOpen: false, historyTab: "chat" });
    useWorkspacesStore.setState({
      workspaces: [workspace],
      expandedWorkspaceId: workspace.id,
      expandedProjectId: "project-1",
    });
  });

  // 多项目工作空间：显式选中优先；无选中或选中项已被移除时兜底第一个项目
  it.each<[string | null, string]>([
    [null, "project-1"],
    ["project-2", "project-2"],
    ["removed-project", "project-1"],
  ])("expandedProjectId=%s 时 Git 视图挂 %s", (expandedProjectId, expected) => {
    useWorkspacesStore.setState({ expandedProjectId });

    renderDock();

    expect(screen.getByTestId("right-dock-git")).toHaveTextContent(expected);
    expect(screen.queryByText("工作空间中没有项目")).not.toBeInTheDocument();
  });

  it("工作空间没有项目时才显示空态", () => {
    useWorkspacesStore.setState({
      workspaces: [{ ...workspace, projects: [] }],
      expandedProjectId: null,
    });

    renderDock();

    expect(screen.getByText("工作空间中没有项目")).toBeInTheDocument();
    expect(screen.queryByTestId("right-dock-git")).not.toBeInTheDocument();
    expect(screen.queryByTestId("right-dock-files")).not.toBeInTheDocument();
  });

  it("Git 视图直挂 Git section", () => {
    renderDock();

    expect(screen.getByTestId("right-dock-git")).toHaveTextContent("project-1");
    expect(screen.queryByTestId("right-dock-files")).not.toBeInTheDocument();
  });

  it("文件视图直挂文件 section", () => {
    useRightDockStore.setState({ activeView: "files" });

    renderDock();

    expect(screen.getByTestId("right-dock-files")).toHaveTextContent("project-1");
    expect(screen.getByTestId("right-dock-git")).not.toBeVisible();
  });

  it("shows a remote files tab for the selected SSH machine", () => {
    useSshRemoteFilesStore.getState().openMachine("m-1", "/srv/app");
    useRightDockStore.setState({ activeView: "sshFiles" });

    renderDock();

    expect(screen.getByRole("tab", { name: /Remote Files|远程文件/ })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getByTestId("right-dock-ssh-files")).toBeInTheDocument();
  });

  it("折叠时不再渲染面板或常驻图标条", () => {
    useRightDockStore.setState({ visible: false, activeView: "git" });

    renderDock();

    expect(screen.queryByTestId("right-dock-panel")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Git" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "文件" })).not.toBeInTheDocument();
  });

  it("在面板内切换 Git 与文件视图且不折叠", async () => {
    const user = userEvent.setup();
    renderDock();

    const gitTab = screen.getByRole("tab", { name: "Git" });
    const filesTab = screen.getByRole("tab", { name: "文件" });
    expect(gitTab).toHaveAttribute("aria-selected", "true");
    expect(filesTab).toHaveAttribute("aria-selected", "false");

    await user.click(filesTab);
    expect(useRightDockStore.getState()).toMatchObject({ visible: true, activeView: "files" });
    expect(screen.getByTestId("right-dock-files")).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: "文件" }));
    expect(useRightDockStore.getState().visible).toBe(true);
  });

  it("只为启用且位于右坞的模块注册扩展 tab", () => {
    useModulePrefsStore.getState().setPosition("ssh", "rightDock");
    useModulePrefsStore.getState().setPosition("todo", "hidden");
    useModulePrefsStore.getState().setEnabled("orchestration", false);

    renderDock();

    expect(screen.getByRole("tab", { name: "设备" })).toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "TodoList" })).not.toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "任务编排" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "通知" })).toBeInTheDocument();
    // 会话历史并进了对话的历史面板，竖栏里不再单独占一格。
    expect(screen.queryByRole("tab", { name: "会话历史" })).not.toBeInTheDocument();
  });

  it("视图图标竖排在最右侧，对话排第一", () => {
    renderDock();

    const rail = screen.getByTestId("right-dock-rail");
    const ids = Array.from(rail.querySelectorAll("[data-rail-id]")).map((node) => node.getAttribute("data-rail-id"));
    expect(ids.slice(0, 3)).toEqual(["chat", "files", "git"]);
    expect(screen.getByTestId("right-dock-panel").lastElementChild).toBe(rail);
  });

  it("AI 面板 tab 显示琥珀未读点并切换到驻留内容", async () => {
    const user = userEvent.setup();
    useAiPanelStore.setState({ activePanelId: "panel-1", unreadPanelIds: ["panel-1"] });
    renderDock();

    expect(screen.getByTestId("right-dock-rail-badge-aiPanel")).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "通知" }));

    expect(useRightDockStore.getState().activeView).toBe("aiPanel");
    expect(screen.getByTestId("right-dock-ai-panel")).toBeInTheDocument();
    expect(useAiPanelStore.getState().unreadPanelIds).toEqual([]);
  });

  it("对话视图开一个跟随当前项目的新对话", () => {
    useRightDockStore.setState({ activeView: "chat" });

    renderDock();

    expect(screen.getByRole("tab", { name: "对话" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByTestId("right-dock-chat-body")).toHaveTextContent("/workspace/alpha");
    expect(useDockChatStore.getState().chats).toHaveLength(1);
  });

  it("旧的会话历史视图转到对话历史面板的终端会话页，并接收当前项目上下文", () => {
    useRightDockStore.setState({ activeView: "sessionHistory" });

    renderDock();

    expect(useRightDockStore.getState().activeView).toBe("chat");
    expect(useDockChatStore.getState()).toMatchObject({ historyOpen: true, historyTab: "terminal" });
    expect(screen.getByTestId("right-dock-session-history")).toHaveTextContent("project-1");
  });

  it("renders task orchestration as a compact right dock view", async () => {
    const user = userEvent.setup();
    renderDock();

    const orchestrationTab = screen.getByRole("tab", { name: "任务编排" });
    await user.click(orchestrationTab);

    expect(useRightDockStore.getState().activeView).toBe("orchestration");
    expect(screen.getByTestId("right-dock-orchestration")).toHaveTextContent("compact orchestration");
  });

  it("工作台挪到右坞后挂紧凑画布（没有回概览按钮）", async () => {
    const user = userEvent.setup();
    useModulePrefsStore.getState().setPosition("workbench", "rightDock");
    renderDock();

    await user.click(screen.getByRole("tab", { name: "工作台" }));

    expect(useRightDockStore.getState().activeView).toBe("workbench");
    expect(await screen.findByTestId("right-dock-workbench-view")).toHaveTextContent(/^compact$/);
  });

  it("工作台不在右坞时没有它的 tab，残留的视图回落到 Git", () => {
    useRightDockStore.setState({ activeView: "workbench" });
    renderDock();

    expect(screen.queryByRole("tab", { name: "工作台" })).not.toBeInTheDocument();
    expect(screen.queryByTestId("right-dock-workbench-view")).not.toBeInTheDocument();
    expect(useRightDockStore.getState().activeView).toBe("git");
  });

  it("SSH tab 驻留坞内并复用终端打开回调", async () => {
    const user = userEvent.setup();
    const onOpenTerminal = vi.fn();
    useModulePrefsStore.getState().setPosition("ssh", "rightDock");
    renderDock(onOpenTerminal);

    await user.click(screen.getByRole("tab", { name: "设备" }));

    expect(useRightDockStore.getState().activeView).toBe("ssh");
    expect(screen.getByTestId("right-dock-ssh")).toBeInTheDocument();
    expect(screen.queryByTestId("right-dock-git")).not.toBeInTheDocument();

    await user.click(screen.getByTestId("right-dock-ssh"));
    expect(onOpenTerminal).toHaveBeenCalledWith(expect.objectContaining({
      path: "ssh://host/project",
    }));
  });

  it("双击拖柄可折叠", () => {
    renderDock();

    fireEvent.doubleClick(screen.getByRole("separator", { name: "调整右侧面板宽度" }));
    expect(screen.queryByTestId("right-dock-panel")).not.toBeInTheDocument();
  });

  it("从左缘向左拖动会增宽，并在抬起时持久化钳制后的宽度", () => {
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
      callback(0);
      return 0;
    });
    renderDock();
    const panel = screen.getByTestId("right-dock-panel");
    const sash = screen.getByRole("separator", { name: "调整右侧面板宽度" });

    fireEvent.pointerDown(sash, { clientX: 500 });
    fireEvent.pointerMove(document, { clientX: 400 });
    expect(panel).toHaveStyle({ width: "440px" });

    fireEvent.pointerMove(document, { clientX: -300 });
    expect(panel).toHaveStyle({ width: "720px" });

    fireEvent.pointerUp(document);
    expect(useRightDockStore.getState().width).toBe(720);
  });

  it("Git 视图顶栏「让对话审阅」切到对话并预填当前项目的审阅 prompt", () => {
    renderDock();
    fireEvent.click(screen.getByTestId("right-dock-review-with-chat"));
    const dock = useDockChatStore.getState();
    expect(useRightDockStore.getState().activeView).toBe("chat");
    expect(dock.chats.find((chat) => chat.id === dock.activeId)?.cwd).toBe("/workspace/alpha");
    expect(takePendingDraft(dock.activeId!)).toContain("Alpha");
  });

  it("Git 分组上的审阅入口针对该分组的项目", () => {
    renderDock();
    fireEvent.click(screen.getByTestId("git-group-review"));
    const dock = useDockChatStore.getState();
    expect(dock.chats.find((chat) => chat.id === dock.activeId)?.cwd).toBe("/workspace/beta");
    expect(takePendingDraft(dock.activeId!)).toContain("Beta");
  });

  it("其他视图不显示审阅按钮", () => {
    useRightDockStore.setState({ activeView: "files" });
    renderDock();
    expect(screen.queryByTestId("right-dock-review-with-chat")).not.toBeInTheDocument();
  });

  it("竖栏悬停提示带上视图快捷键", async () => {
    const previous = useSettingsStore.getState().settings;
    useSettingsStore.setState({ settings: { shortcuts: { bindings: { "focus-dock-view-3": "Ctrl+Alt+3" } } } as never });
    try {
      renderDock();
      await userEvent.hover(screen.getByRole("tab", { name: /Git/ }));
      expect(await screen.findByRole("tooltip")).toHaveTextContent(/Git.*(Ctrl\+Alt\+3|⌥⌘3)/);
    } finally {
      useSettingsStore.setState({ settings: previous });
    }
  });
});
