import "@/i18n";
import i18n from "i18next";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Tab } from "@/types";
import TabContentRenderer from "./TabContentRenderer";

const reclaimPoppedOutTabFromPlaceholder = vi.fn();
vi.mock("@/components/notifications/notificationActions", () => ({
  reclaimPoppedOutTabFromPlaceholder: (...args: unknown[]) => reclaimPoppedOutTabFromPlaceholder(...args),
}));

vi.mock("./TerminalTabContent", () => ({
  default: ({ tab, showStatusBar }: {
    tab: Tab;
    showStatusBar?: boolean;
  }) => (
    <div
      data-testid="terminal-tab-content"
      data-tab-id={tab.id}
      data-status-bar={String(Boolean(showStatusBar))}
    />
  ),
}));

vi.mock("./BrowserTabContent", () => ({
  default: ({ tab }: { tab: Tab }) => (
    <div data-testid="browser-tab-content" data-tab-id={tab.id} />
  ),
}));
vi.mock("./NewTabPage", () => ({ default: ({ tab }: { tab: Tab }) => <div data-testid="new-tab-page">{tab.id}</div> }));
vi.mock("@/components/review/SessionReviewContent", () => ({ default: ({ checkpointChatId }: { checkpointChatId: string }) => <div data-testid="review-content">{checkpointChatId}</div> }));

vi.mock("@/services/popupWindowService", () => ({
  popOutTab: vi.fn(),
  isTabPoppedOut: vi.fn(() => false),
  markTabReclaimed: vi.fn(),
  getPoppedTabs: vi.fn(() => []),
}));

vi.mock("@/components/memory/MemoryManager", () => ({
  default: () => <div data-testid="memory-manager" />,
}));
vi.mock("@/components/explorer/FileExplorerView", () => ({
  default: ({ projectPath }: { projectPath: string }) => (
    <div data-testid="file-explorer" data-project-path={projectPath} />
  ),
}));
vi.mock("@/components/editor/EditorView", () => ({
  default: ({ filePath, tabId, paneId }: { filePath: string; tabId: string; paneId: string }) => (
    <div data-testid="editor-view" data-file-path={filePath} data-tab-id={tabId} data-pane-id={paneId} />
  ),
}));

function makeTab(overrides?: Partial<Tab>): Tab {
  return {
    id: "tab-1",
    title: "Tab",
    contentType: "terminal",
    projectId: "proj-1",
    projectPath: "/tmp/proj",
    sessionId: null,
    ...overrides,
  } as Tab;
}

function renderContent(tab: Tab, options?: { isPoppedOut?: boolean; showTerminalStatusBar?: boolean }) {
  return render(
    <TabContentRenderer
      tab={tab}
      layoutActive
      showTerminalStatusBar={options?.showTerminalStatusBar}
      paneId="pane-1"
      isPoppedOut={options?.isPoppedOut}
      onSessionCreated={vi.fn()}
      onSessionExited={vi.fn()}
      onTerminalRef={vi.fn()}
    />
  );
}

describe("TabContentRenderer", () => {
  afterEach(() => {
    vi.clearAllMocks();
  });

  it("renders terminal content with the grid status-bar flag for a terminal tab with a project path", () => {
    renderContent(makeTab(), { showTerminalStatusBar: true });

    const terminal = screen.getByTestId("terminal-tab-content");
    expect(terminal).toHaveAttribute("data-tab-id", "tab-1");
    expect(terminal).toHaveAttribute("data-status-bar", "true");
  });

  it.each<[string, Partial<Tab>]>([
    ["a terminal tab without a project path", { projectPath: "" }],
    ["an editor tab missing a file path", { contentType: "editor" }],
    ["an unknown content type", { contentType: "unknown" as Tab["contentType"] }],
  ])("renders nothing for %s", (_label, overrides) => {
    const { container } = renderContent(makeTab(overrides));

    expect(container).toBeEmptyDOMElement();
  });

  it("shows the popped-out placeholder and reclaims via the confirmed close path", async () => {
    const user = userEvent.setup();
    reclaimPoppedOutTabFromPlaceholder.mockResolvedValue(true);

    renderContent(makeTab(), { isPoppedOut: true });

    expect(screen.queryByTestId("terminal-tab-content")).not.toBeInTheDocument();
    expect(screen.getByText(i18n.t("poppedOutPlaceholder", { ns: "panes" }))).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: new RegExp(i18n.t("reclaimTab", { ns: "panes" })) }));

    // 不再直接回收：交给确认式路径（关窗 → 确认销毁 → 回收；不明则唤起弹出窗口）。
    expect(reclaimPoppedOutTabFromPlaceholder).toHaveBeenCalledWith("tab-1");
  });

  it("renders the file explorer for a file-explorer tab", async () => {
    renderContent(makeTab({ contentType: "file-explorer" }));

    expect(await screen.findByTestId("file-explorer")).toHaveAttribute(
      "data-project-path",
      "/tmp/proj"
    );
  });

  it("renders the editor with file, tab and pane wiring", async () => {
    renderContent(makeTab({ contentType: "editor", filePath: "/tmp/proj/a.ts" }));

    const editor = await screen.findByTestId("editor-view");
    expect(editor).toHaveAttribute("data-file-path", "/tmp/proj/a.ts");
    expect(editor).toHaveAttribute("data-tab-id", "tab-1");
    expect(editor).toHaveAttribute("data-pane-id", "pane-1");
  });

  it("renders the memory manager for its tab type", async () => {
    renderContent(makeTab({ contentType: "memory-manager" }));
    expect(await screen.findByTestId("memory-manager")).toBeInTheDocument();
  });

  it("renders browser content for a browser tab with a real URL", async () => {
    renderContent(makeTab({
      contentType: "browser",
      browserUrl: "http://localhost:5173/",
    }));

    const browser = await screen.findByTestId("browser-tab-content");
    expect(browser).toHaveAttribute("data-tab-id", "tab-1");
  });

  it("renders the local tool page without creating a native browser for about:blank", async () => {
    renderContent(makeTab({ contentType: "browser", browserUrl: "about:blank" }));
    expect(await screen.findByTestId("new-tab-page")).toHaveTextContent("tab-1");
    expect(screen.queryByTestId("browser-tab-content")).not.toBeInTheDocument();
  });

  it("renders files opened without a project and keeps reviews in the panel", async () => {
    const result = renderContent(makeTab({ contentType: "editor", projectPath: "", filePath: "/tmp/notes.md" }));
    expect(await screen.findByTestId("editor-view")).toHaveAttribute("data-file-path", "/tmp/notes.md");
    result.unmount();
    renderContent(makeTab({ contentType: "review", reviewChatId: "agent-id" }));
    expect(await screen.findByTestId("review-content")).toHaveTextContent("agent-id");
  });
});
