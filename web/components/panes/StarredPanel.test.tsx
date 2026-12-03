import "@/i18n";
import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePanesStore, useTerminalStatusStore } from "@/stores";
import type { LayoutEntry, Panel, Tab, TerminalStatusInfo } from "@/types";
import StarredPanel from "./StarredPanel";

// 镜像格子挂真实 TerminalView（xterm）——jsdom 下 mock 成 sessionId 标记节点
vi.mock("./TerminalView", () => ({
  default: ({ sessionId, viewRole, drivesBackendPty }: { sessionId: string | null; viewRole?: string; drivesBackendPty?: boolean }) => (
    <div
      data-testid="mirror-terminal"
      data-session-id={sessionId}
      data-view-role={viewRole}
      data-drives-backend-pty={String(drivesBackendPty)}
    />
  ),
}));

function makeTerminalTab(overrides?: Partial<Tab>): Tab {
  return {
    id: "tab-1",
    title: "Project One",
    contentType: "terminal",
    projectId: "project-1",
    projectPath: "/tmp/project-one",
    sessionId: "session-1",
    terminalRootPane: {
      type: "leaf",
      id: "leaf-1",
      sessionId: "session-1",
    },
    activeTerminalPaneId: "leaf-1",
    ...overrides,
  };
}

function makePanel(tab: Tab, id = "pane-1"): Panel {
  return {
    type: "panel",
    id,
    tabs: [tab],
    activeTabId: tab.id,
  };
}

function makeLayout(id: string, name: string, rootPane: Panel, kind: LayoutEntry["kind"] = "normal"): LayoutEntry {
  return {
    id,
    name,
    kind,
    rootPane,
    activePaneId: rootPane.id,
  };
}

/** 只保留一个普通布局，其唯一窗格持有给定 tab */
function setSingleLayout(tab: Tab) {
  const rootPane = makePanel(tab);
  usePanesStore.setState({
    rootPane,
    layouts: [makeLayout("layout-1", "布局 1", rootPane)],
    currentLayoutId: "layout-1",
  });
}

describe("StarredPanel", () => {
  beforeEach(() => {
    const rootPane = makePanel(makeTerminalTab({ starred: true }));
    const starredRootPane = makePanel(makeTerminalTab({ id: "starred-placeholder", title: "Starred Placeholder" }), "pane-starred");
    usePanesStore.setState({
      rootPane,
      activePaneId: rootPane.id,
      layouts: [
        makeLayout("layout-1", "布局 1", rootPane),
        makeLayout("layout-starred", "星标", starredRootPane, "starred"),
      ],
      currentLayoutId: "layout-1",
      closedTabs: [],
      poppedOutTabs: new Set<string>(),
    });

    const status: TerminalStatusInfo = {
      sessionId: "session-1",
      status: "active",
      lastOutputAt: 1,
      updatedAt: 1,
    };
    useTerminalStatusStore.setState({ statusMap: new Map([[status.sessionId, status]]) });
  });

  it("renders starred tabs without resubscribing to a fresh store snapshot", () => {
    render(<StarredPanel />);

    expect(screen.getByText("Project One")).toBeInTheDocument();
    expect(screen.getByText("布局 1")).toBeInTheDocument();
  });

  it("mounts a passive terminal mirror bound to the original tab's session", () => {
    render(<StarredPanel />);

    const mirror = screen.getByTestId("mirror-terminal");
    expect(mirror).toHaveAttribute("data-session-id", "session-1");
    // 镜像不驱动 PTY 尺寸：网格跟随 PTY（终端原样），不按格子 fit。
    expect(mirror).toHaveAttribute("data-view-role", "mirror");
    expect(mirror).toHaveAttribute("data-drives-backend-pty", "false");
  });

  it("renders a single slim tile header and no page header above the grid", () => {
    render(<StarredPanel />);

    const headers = screen.getAllByTestId("starred-tile-header");
    expect(headers).toHaveLength(1);
    expect(headers[0].className).toContain("h-[22px]");
    // 旧页头（星标标题 + 「N 个标签」）已移除，终端直接从格子标题下开始。
    expect(screen.queryByText(/个标签|tab\(s\)/)).not.toBeInTheDocument();
    expect(screen.queryByText(/^(星标|Starred)$/)).not.toBeInTheDocument();
  });

  it("double-clicking the tile header jumps to the original tab", () => {
    const openStarredTab = vi.fn();
    usePanesStore.setState({ openStarredTab } as never);

    render(<StarredPanel />);
    fireEvent.doubleClick(screen.getByTestId("starred-tile-header"));

    expect(openStarredTab).toHaveBeenCalledWith("tab-1");
  });

  it("keeps the empty state when nothing is starred", () => {
    setSingleLayout(makeTerminalTab({ starred: false }));

    render(<StarredPanel />);

    expect(screen.getByText(/暂无星标|No starred tabs/)).toBeInTheDocument();
    expect(screen.queryByTestId("starred-tile-header")).not.toBeInTheDocument();
  });

  it("shows a placeholder instead of a mirror when the session has not started", () => {
    setSingleLayout(
      makeTerminalTab({
        starred: true,
        sessionId: null,
        terminalRootPane: { type: "leaf", id: "leaf-1", sessionId: null },
      }),
    );

    render(<StarredPanel />);

    expect(screen.queryByTestId("mirror-terminal")).not.toBeInTheDocument();
  });

  it("jump button navigates back to the original tab", () => {
    const openStarredTab = vi.fn();
    usePanesStore.setState({ openStarredTab } as never);

    render(<StarredPanel />);
    fireEvent.click(screen.getByRole("button", { name: /打开|Open/ }));

    expect(openStarredTab).toHaveBeenCalledWith("tab-1");
  });

  it("removes the mirror when the tab is unstarred", () => {
    const { rerender } = render(<StarredPanel />);
    expect(screen.getByTestId("mirror-terminal")).toBeInTheDocument();

    setSingleLayout(makeTerminalTab({ starred: false }));
    rerender(<StarredPanel />);

    expect(screen.queryByTestId("mirror-terminal")).not.toBeInTheDocument();
  });
});
