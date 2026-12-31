import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { createPanel } from "@/lib/paneTree";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTabAttentionStore } from "@/stores/useTabAttentionStore";
import type { Tab } from "@/types";
import WorkspaceTerminalRowMenu from "@/components/sidebar/WorkspaceTerminalRowMenu";
import TabContextMenu from "./TabContextMenu";

type MenuSource = "tab" | "workspace";

function openMenu(source: MenuSource, contentType: Tab["contentType"] = "terminal") {
  const tab: Tab = {
    id: "source", contentType, title: "Source", projectId: "p1", projectPath: "/repo", sessionId: null,
  };
  const panel = createPanel(tab);
  const currentPanel = createPanel({ ...tab, id: "other", title: "Other" });
  usePanesStore.setState({
    rootPane: currentPanel, activePaneId: currentPanel.id, currentLayoutId: "other-layout",
    layouts: [
      { id: "target-layout", name: "Target", rootPane: panel, activePaneId: panel.id },
      { id: "other-layout", name: "Other", rootPane: currentPanel, activePaneId: currentPanel.id },
    ],
  });
  const rename = vi.fn();
  render(source === "workspace" ? (
    <WorkspaceTerminalRowMenu tabId={tab.id} onRename={rename}><button>Source</button></WorkspaceTerminalRowMenu>
  ) : (
    <TabContextMenu
      tab={tab} index={0} paneId={panel.id} tabs={[tab]} t={i18n.getFixedT("zh-CN", "panes")}
      startRename={rename} onClose={vi.fn()} onTogglePin={vi.fn()} onToggleStar={vi.fn()}
      onSplitAndMoveRight={vi.fn()} onSplitAndMoveDown={vi.fn()} moveTargets={[]}
      onMoveTabToPane={vi.fn()} layoutMoveTargets={[]} onMoveTabToLayoutPane={vi.fn()}
      onSplitTerminalRight={vi.fn()} onSplitTerminalDown={vi.fn()} onCloseTerminalPane={vi.fn()}
      onCloseTabsToLeft={vi.fn()} onCloseTabsToRight={vi.fn()} onCloseOtherTabs={vi.fn()}
    ><button>Source</button></TabContextMenu>
  ));
  fireEvent.contextMenu(screen.getByText("Source"));
  return { panel, currentPanel, rename };
}

beforeEach(() => {
  useTabAttentionStore.setState({ entries: {} });
});

afterEach(() => {
  useTabAttentionStore.setState({ entries: {} });
});

describe.each<MenuSource>(["tab", "workspace"])("%s completion menu", (source) => {
  it.each(["terminal", "agent-chat"] as const)("acknowledges only the selected %s without navigating or renaming", async (contentType) => {
    const user = userEvent.setup();
    useTabAttentionStore.getState().markAttention("source", "completed", 10_000);
    useTabAttentionStore.getState().markAttention("other", "completed", 20_000);
    const { currentPanel, rename } = openMenu(source, contentType);
    await user.click(await screen.findByRole("menuitem", { name: "已查看" }));
    expect(useTabAttentionStore.getState().entries).toEqual({ other: { reason: "completed", at: 20_000 } });
    expect(usePanesStore.getState().currentLayoutId).toBe("other-layout");
    expect(usePanesStore.getState().activePaneId).toBe(currentPanel.id);
    expect(rename).not.toHaveBeenCalled();
  });

  it.each(["error", "waiting-input", null] as const)("does not offer acknowledgement for %s", async (reason) => {
    if (reason) useTabAttentionStore.getState().markAttention("source", reason);
    openMenu(source);
    await screen.findByRole("menuitem", { name: "重命名" });
    expect(screen.queryByRole("menuitem", { name: "已查看" })).not.toBeInTheDocument();
    expect(useTabAttentionStore.getState().entries.source?.reason ?? null).toBe(reason);
  });

  it("removes acknowledgement when a new error arrives while the menu is open", async () => {
    useTabAttentionStore.getState().markAttention("source", "completed", 10_000);
    openMenu(source);
    await screen.findByRole("menuitem", { name: "已查看" });
    act(() => useTabAttentionStore.getState().markAttention("source", "error", 20_000));
    expect(screen.queryByRole("menuitem", { name: "已查看" })).not.toBeInTheDocument();
    expect(useTabAttentionStore.getState().entries.source).toEqual({ reason: "error", at: 20_000 });
  });
});
