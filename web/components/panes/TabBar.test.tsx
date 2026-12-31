import i18n from "@/i18n";
import { act, render, screen, fireEvent, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DndContext } from "@dnd-kit/core";
import { useQuickCommandsStore } from "@/stores";
import { useSessionPromptStore } from "@/stores/useSessionPromptStore";
import type { AgentChatSessionState } from "@/stores/useAgentChatStore";
import { lastUserText } from "./useTabLastPrompt";
import TabBar from "./TabBar";
import type { QuickCommand, Tab } from "@/types";

const executeQuickCommand = vi.fn();

vi.mock("@/lib/quickCommandExecution", async (importOriginal) => {
  const original = await importOriginal<typeof import("@/lib/quickCommandExecution")>();
  return {
    ...original,
    executeQuickCommand: (...args: unknown[]) => executeQuickCommand(...args),
  };
});

const scrollIntoViewMock = vi.fn();

Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
  configurable: true,
  value: scrollIntoViewMock,
});

function makeTab(id: string, title: string): Tab {
  return {
    id,
    title,
    contentType: "terminal",
    projectId: "proj-1",
    projectPath: "/tmp/proj1",
    sessionId: null,
    terminalRootPane: {
      type: "leaf",
      id: `terminal-pane-${id}`,
      sessionId: null,
    },
    activeTerminalPaneId: `terminal-pane-${id}`,
  };
}

function quickCommand(overrides: Partial<QuickCommand> = {}): QuickCommand {
  return {
    id: "quick-1",
    name: "Run tests",
    kind: "terminal",
    text: "cargo test",
    appendEnter: true,
    target: "currentPane",
    createdAt: "2026-07-25T00:00:00.000Z",
    updatedAt: "2026-07-25T00:00:00.000Z",
    ...overrides,
  };
}

type TabBarOptions = {
  tabs?: Tab[];
  activeId?: string;
  onRename?: (tabId: string, newTitle: string) => void;
  onFullscreen?: (tabId: string) => void;
  layoutMoveTargets?: { id: string; label: string; panes: { id: string; label: string }[] }[];
  onMoveTabToLayoutPane?: (tabId: string, targetLayoutId: string, targetPaneId: string) => void;
  onEditWorkspaceEnvironment?: (tab: Tab) => void;
  canEditWorkspaceEnvironment?: (tab: Tab) => boolean;
  onCloneTab?: (tab: Tab) => void;
  onToggleFullscreen?: (tabId: string) => void;
  isPaneFullscreen?: boolean;
  onAddSsh?: () => void;
};

function tabBarElement({
  tabs = [makeTab("tab-1", "Alpha")],
  activeId = tabs[0]?.id ?? "",
  onRename = vi.fn(),
  onFullscreen = vi.fn(),
  layoutMoveTargets = [],
  onMoveTabToLayoutPane = vi.fn(),
  onEditWorkspaceEnvironment,
  canEditWorkspaceEnvironment,
  onCloneTab,
  onToggleFullscreen,
  isPaneFullscreen,
  onAddSsh,
}: TabBarOptions = {}) {
  return (
    <DndContext>
      <TabBar
        paneId="pane-1"
        tabs={tabs}
        activeId={activeId}
        onSelect={vi.fn()}
        onClose={vi.fn()}
        onTogglePin={vi.fn()}
        onToggleStar={vi.fn()}
        newTab={{ onAdd: vi.fn(), onAddSsh }}
        onFullscreen={onFullscreen}
        onRename={onRename}
        onSplitAndMoveRight={vi.fn()}
        onSplitAndMoveDown={vi.fn()}
        moveTargets={[]}
        onMoveTabToPane={vi.fn()}
        layoutMoveTargets={layoutMoveTargets}
        onMoveTabToLayoutPane={onMoveTabToLayoutPane}
        onSplitTerminalRight={vi.fn()}
        onSplitTerminalDown={vi.fn()}
        onCloseTerminalPane={vi.fn()}
        onCloseTabsToLeft={vi.fn()}
        onCloseTabsToRight={vi.fn()}
        onCloseOtherTabs={vi.fn()}
        onEditWorkspaceEnvironment={onEditWorkspaceEnvironment}
        canEditWorkspaceEnvironment={canEditWorkspaceEnvironment}
        onCloneTab={onCloneTab}
        onToggleFullscreen={onToggleFullscreen}
        isPaneFullscreen={isPaneFullscreen}
      />
    </DndContext>
  );
}

function renderTabBar(options: TabBarOptions = {}) {
  return render(tabBarElement(options));
}

/** 标签右键菜单把次要动作收进了子菜单：先点开对应的子菜单再找菜单项。 */
async function openTabSubmenu(name: RegExp) {
  fireEvent.click(await screen.findByRole("menuitem", { name }));
}

describe("TabBar", () => {
  beforeEach(() => {
    executeQuickCommand.mockReset();
    executeQuickCommand.mockResolvedValue(undefined);
    useQuickCommandsStore.setState({ commands: [], activeProjectPath: null });
  });

  afterEach(() => {
    scrollIntoViewMock.mockReset();
    vi.restoreAllMocks();
  });

  it("opens the SSH manager from the new-tab menu", async () => {
    const user = userEvent.setup();
    const onAddSsh = vi.fn();
    renderTabBar({ onAddSsh });

    await user.click(screen.getByRole("button", { name: i18n.t("panes:newTabMenu") }));
    await user.click(await screen.findByRole("menuitem", { name: i18n.t("panes:newSshTab") }));

    expect(onAddSsh).toHaveBeenCalledOnce();
  });

  it("keeps new-tab and split tools outside the horizontal tab viewport", () => {
    renderTabBar({ tabs: Array.from({ length: 20 }, (_, index) => makeTab(`tab-${index}`, `Long title ${index}`)) });
    const tools = screen.getByTestId("pane-tabbar-tools");
    expect(tools).toContainElement(screen.getByRole("button", { name: i18n.t("panes:newTab") }));
    expect(screen.getByTestId("pane-tabbar-scroll")).not.toContainElement(tools);
  });

  it("右键重命名后应进入编辑态并提交新标题", async () => {
    const user = userEvent.setup();
    const onRename = vi.fn();
    renderTabBar({ onRename });

    fireEvent.contextMenu(screen.getByText("Alpha"));

    await user.click(await screen.findByRole("menuitem", { name: "重命名" }));

    const input = await screen.findByDisplayValue("Alpha");
    await waitFor(() => expect(input).toHaveFocus());
    fireEvent.blur(input);
    expect(screen.getByDisplayValue("Alpha")).toBeInTheDocument();
    expect(onRename).not.toHaveBeenCalled();

    await user.clear(input);
    await user.type(input, "Beta{enter}");

    expect(onRename).toHaveBeenCalledWith("tab-1", "Beta");
  });

  it("重命名时点击输入框外应确认并退出编辑态", async () => {
    const user = userEvent.setup();
    const onRename = vi.fn();
    renderTabBar({ onRename });

    fireEvent.contextMenu(screen.getByText("Alpha"));
    await user.click(await screen.findByRole("menuitem", { name: "重命名" }));

    const input = await screen.findByDisplayValue("Alpha");
    await waitFor(() => expect(input).toHaveFocus());
    await user.clear(input);
    await user.type(input, "Outside");
    await user.click(screen.getByRole("button", { name: String(i18n.t("panes:newTab")) }));

    expect(onRename).toHaveBeenCalledWith("tab-1", "Outside");
    expect(screen.queryByDisplayValue("Outside")).not.toBeInTheDocument();
  });

  it("双击标题后应进入编辑态，且不触发全屏", async () => {
    const user = userEvent.setup();
    const onRename = vi.fn();
    const onFullscreen = vi.fn();
    renderTabBar({ onRename, onFullscreen });

    await user.dblClick(screen.getByText("Alpha"));

    const input = await screen.findByDisplayValue("Alpha");
    await user.clear(input);
    await user.type(input, "Gamma{enter}");

    expect(onFullscreen).not.toHaveBeenCalled();
    expect(onRename).toHaveBeenCalledWith("tab-1", "Gamma");
  });

  it("opens the workspace environment editor from a tab context menu", async () => {
    const user = userEvent.setup();
    const tab = {
      ...makeTab("tab-1", "Alpha"),
      workspaceName: "workspace-alpha",
    };
    const onEditWorkspaceEnvironment = vi.fn();
    renderTabBar({
      tabs: [tab],
      onEditWorkspaceEnvironment,
      canEditWorkspaceEnvironment: () => true,
    });

    fireEvent.contextMenu(screen.getByText("Alpha"));

    await openTabSubmenu(/更多|More/);
    await user.click(await screen.findByRole("menuitem", { name: /编辑运行环境|Edit Environment/i }));

    expect(onEditWorkspaceEnvironment).toHaveBeenCalledWith(tab);
  });

  it("keeps the top level of the tab menu short; secondary actions live in submenus", async () => {
    renderTabBar({ tabs: [makeTab("tab-1", "Alpha"), makeTab("tab-2", "Beta")], onCloneTab: vi.fn(), onToggleFullscreen: vi.fn() });
    fireEvent.contextMenu(screen.getByText("Alpha"));
    await screen.findByRole("menuitem", { name: /重命名|Rename/ });
    const topLevel = screen.getAllByRole("menuitem").map((item) => item.textContent?.trim());
    expect(topLevel.length).toBeLessThanOrEqual(10);
    // 次要动作不在顶层
    for (const hidden of [/克隆终端|Clone Terminal/i, /进入全屏|Enter fullscreen/i, /添加星标|Star/i, /终端 · 右切|Split terminal right/i]) {
      expect(screen.queryByRole("menuitem", { name: hidden })).not.toBeInTheDocument();
    }
    for (const group of [/^拆分$|^Split$/, /移动到|Move to/, /更多|More/]) {
      expect(screen.getByRole("menuitem", { name: group })).toBeInTheDocument();
    }
  });

  it("克隆终端菜单项应回传整个 tab", async () => {
    const user = userEvent.setup();
    const tab = makeTab("tab-1", "Alpha");
    const onCloneTab = vi.fn();
    renderTabBar({ tabs: [tab], onCloneTab });

    fireEvent.contextMenu(screen.getByText("Alpha"));

    await openTabSubmenu(/更多|More/);
    await user.click(await screen.findByRole("menuitem", { name: /克隆终端|Clone Terminal/i }));

    expect(onCloneTab).toHaveBeenCalledWith(tab);
  });

  it("opens the conversation fork dialog for the active terminal leaf", async () => {
    const tab = makeTab("tab-1", "Alpha");
    if (tab.terminalRootPane?.type === "leaf") {
      tab.terminalRootPane.cliTool = "codex";
      tab.terminalRootPane.resumeId = "source-id";
    }
    renderTabBar({ tabs: [tab] });
    fireEvent.contextMenu(screen.getByText("Alpha"));
    await userEvent.click(await screen.findByRole("menuitem", { name: i18n.t("panes:forkChat") }));
    expect(await screen.findByRole("dialog", { name: i18n.t("panes:forkChat") })).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: i18n.t("panes:forkWorktree") })).toBeEnabled();
  });

  it("快捷命令子菜单禁用无会话的当前 pane 命令并执行可用命令", async () => {
    const user = userEvent.setup();
    const tab = makeTab("tab-1", "Alpha");
    const current = quickCommand({ id: "current", name: "Current command" });
    const newTab = quickCommand({ id: "new", name: "New tab command", target: "newTab" });
    const invalidAgent = quickCommand({
      id: "invalid-agent",
      name: "Invalid agent",
      kind: "agentPrompt",
      target: "newTab",
      cliTool: "none",
    });
    useQuickCommandsStore.setState({
      activeProjectPath: tab.projectPath,
      commands: [
        { ...current, scope: "global" },
        { ...newTab, scope: "project" },
        { ...invalidAgent, scope: "global" },
      ],
    });
    renderTabBar({ tabs: [tab] });

    fireEvent.contextMenu(screen.getByText("Alpha"));

    await openTabSubmenu(/更多|More/);
    const trigger = await screen.findByText(/运行快捷命令|Run Quick Command/i);
    await user.hover(trigger);

    const currentItem = await screen.findByRole("menuitem", { name: /Current command/ });
    const newTabItem = await screen.findByRole("menuitem", { name: /New tab command/ });
    const invalidAgentItem = await screen.findByRole("menuitem", { name: /Invalid agent/ });
    expect(currentItem).toHaveAttribute("aria-disabled", "true");
    expect(newTabItem).not.toHaveAttribute("aria-disabled", "true");
    expect(invalidAgentItem).toHaveAttribute("aria-disabled", "true");

    fireEvent.click(newTabItem);

    expect(executeQuickCommand).toHaveBeenCalledWith(newTab, {
      paneId: "pane-1",
      tab,
    });
  });

  it("右键标签不显示其他项目的项目级快捷命令", async () => {
    const user = userEvent.setup();
    const tab = makeTab("tab-1", "Alpha");
    useQuickCommandsStore.setState({
      activeProjectPath: "/tmp/other-project",
      commands: [
        { ...quickCommand({ id: "global", name: "Global command" }), scope: "global" },
        { ...quickCommand({ id: "project", name: "Other project command" }), scope: "project" },
      ],
    });
    renderTabBar({ tabs: [tab] });

    fireEvent.contextMenu(screen.getByText("Alpha"));

    await openTabSubmenu(/更多|More/);
    await user.hover(await screen.findByText(/运行快捷命令|Run Quick Command/i));

    expect(await screen.findByRole("menuitem", { name: /Global command/ })).toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: /Other project command/ })).not.toBeInTheDocument();
  });

  it("写租约被他人持有时右键显示「抢回写权限」并打开确认", async () => {
    const { useLeaseReclaimStore } = await import("@/hooks/leaseReclaim");
    useLeaseReclaimStore.setState({ sessionId: null });
    const user = userEvent.setup();
    const base = makeTab("tab-1", "Alpha");
    const tab: Tab = {
      ...base,
      sessionId: "sess-ro",
      leaseReadOnly: true,
      terminalRootPane: { type: "leaf", id: "terminal-pane-tab-1", sessionId: "sess-ro", leaseReadOnly: true },
    };
    renderTabBar({ tabs: [tab] });

    fireEvent.contextMenu(screen.getByText("Alpha"));
    await user.click(await screen.findByRole("menuitem", { name: /抢回写权限|Take back write access/i }));

    expect(useLeaseReclaimStore.getState().sessionId).toBe("sess-ro");
  });

  it("可写终端标签不显示抢回写权限", async () => {
    renderTabBar();

    fireEvent.contextMenu(screen.getByText("Alpha"));

    await screen.findByRole("menuitem", { name: /重命名|Rename/i });
    expect(
      screen.queryByRole("menuitem", { name: /抢回写权限|Take back write access/i }),
    ).not.toBeInTheDocument();
  });

  it("无 projectPath 的标签不显示克隆终端", async () => {
    const tab = { ...makeTab("tab-1", "Alpha"), projectPath: "" };
    renderTabBar({ tabs: [tab], onCloneTab: vi.fn() });

    fireEvent.contextMenu(screen.getByText("Alpha"));

    await screen.findByRole("menuitem", { name: /重命名|Rename/i });
    expect(
      screen.queryByRole("menuitem", { name: /克隆终端|Clone Terminal/i })
    ).not.toBeInTheDocument();
  });

  it("全屏切换菜单项按当前状态显示进入/退出并触发回调", async () => {
    const user = userEvent.setup();
    const onToggleFullscreen = vi.fn();
    const view = renderTabBar({ onToggleFullscreen, isPaneFullscreen: false });

    fireEvent.contextMenu(screen.getByText("Alpha"));

    await openTabSubmenu(/更多|More/);
    await user.click(await screen.findByRole("menuitem", { name: /进入全屏|Enter Full Screen/i }));
    expect(onToggleFullscreen).toHaveBeenCalledWith("tab-1");

    view.unmount();
    renderTabBar({ onToggleFullscreen, isPaneFullscreen: true });
    fireEvent.contextMenu(screen.getByText("Alpha"));
    await openTabSubmenu(/更多|More/);
    expect(
      await screen.findByRole("menuitem", { name: /退出全屏|Exit Full Screen/i })
    ).toBeInTheDocument();
  });

  it("shows layout move targets in the tab context menu", async () => {
    renderTabBar({
      layoutMoveTargets: [{
        id: "layout-2",
        label: "布局 2",
        panes: [{ id: "pane-2", label: "窗格 1 · Beta" }],
      }],
    });

    fireEvent.contextMenu(screen.getByText("Alpha"));

    await openTabSubmenu(/移动到|Move to/);

    expect(await screen.findByText("发送到布局")).toBeInTheDocument();
  });

  it("maps mouse wheel movement to horizontal tab scrolling", () => {
    renderTabBar({
      tabs: [
        makeTab("tab-1", "Alpha"),
        makeTab("tab-2", "Beta"),
        makeTab("tab-3", "Gamma"),
        makeTab("tab-4", "Delta"),
      ],
    });

    const scrollContainer = screen.getByTestId("pane-tabbar-scroll");
    Object.defineProperty(scrollContainer, "clientWidth", { configurable: true, value: 120 });
    Object.defineProperty(scrollContainer, "scrollWidth", { configurable: true, value: 420 });
    scrollContainer.scrollLeft = 0;

    fireEvent.wheel(scrollContainer, { deltaY: 80 });

    expect(scrollContainer.scrollLeft).toBe(80);
  });

  it("scrolls the active tab into view when the active tab changes", () => {
    const scrollCalls: string[] = [];
    scrollIntoViewMock.mockImplementation(function mockScrollIntoView(this: HTMLElement) {
      scrollCalls.push(this.dataset.tabId ?? "");
    });

    const tabs = [
      makeTab("tab-1", "Alpha"),
      makeTab("tab-2", "Beta"),
      makeTab("tab-3", "Gamma"),
    ];

    const view = renderTabBar({ tabs, activeId: "tab-1" });
    scrollCalls.length = 0;

    view.rerender(tabBarElement({ tabs, activeId: "tab-3" }));

    expect(scrollCalls).toContain("tab-3");
  });
});

describe("标签小标题：你最后发的那句", () => {
  afterEach(() => useSessionPromptStore.setState({ prompts: {} }));

  function terminalTab(): Tab {
    const tab = makeTab("tab-p", "Alpha");
    return {
      ...tab,
      sessionId: "s-active",
      cliTool: "claude",
      terminalRootPane: { type: "leaf", id: "terminal-pane-tab-p", sessionId: "s-active" },
    };
  }

  it("shows the latest prompt on one line and follows new ones", () => {
    useSessionPromptStore.setState({ prompts: { "s-active": "修一下\n登录页", other: "别的会话" } });
    renderTabBar({ tabs: [terminalTab()] });
    expect(screen.getByText("Alpha")).toBeInTheDocument();
    expect(screen.getByTestId("tab-last-prompt")).toHaveTextContent("修一下 登录页");
    act(() => useSessionPromptStore.getState().setPrompt("s-active", "继续检查 CI", true));
    expect(screen.getByTestId("tab-last-prompt")).toHaveTextContent("继续检查 CI");
  });

  it("still shows with many tabs in the densest size", () => {
    useSessionPromptStore.setState({ prompts: { "s-active": "继续做" } });
    const others = Array.from({ length: 8 }, (_, index) => makeTab(`tab-${index}`, `Tab ${index}`));
    renderTabBar({ tabs: [terminalTab(), ...others] });
    expect(screen.getByTestId("tab-last-prompt")).toHaveTextContent("继续做");
  });

  it("stays a single line without a prompt or when it equals the title", () => {
    const { unmount } = renderTabBar({ tabs: [terminalTab()] });
    expect(screen.queryByTestId("tab-last-prompt")).not.toBeInTheDocument();
    unmount();
    useSessionPromptStore.setState({ prompts: { "s-active": "Alpha" } });
    renderTabBar({ tabs: [terminalTab()] });
    expect(screen.queryByTestId("tab-last-prompt")).not.toBeInTheDocument();
  });

  it("takes the user's own last message in a chat", () => {
    const chat = {
      items: [
        { type: "user", id: "1", at: 1, text: "第一句" },
        { type: "user", id: "2", at: 2, text: "第二句" },
        { type: "assistant", id: "3", at: 3, text: "好的" },
        { type: "user", id: "4", at: 4, text: "别的对话交来的", origin: "chat" },
      ],
    } as unknown as AgentChatSessionState;
    expect(lastUserText(chat)).toBe("第二句");
    expect(lastUserText(undefined)).toBeNull();
  });
});
