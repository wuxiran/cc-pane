// 键盘切面板 / 主动跳转后的焦点跟随（lib/paneContentFocus）：
// 真实 Panel（data-pane-tab-id + 终端聚焦器注册）+ 真实 focus-pane-* 命令 + 真实 focusTab，
// 只把 TabContentRenderer 换成带 xterm 替身的极简 DOM（focus 句柄聚焦 leaf 内 textarea）。
import "@/i18n";
import { act, render, waitFor } from "@testing-library/react";
import { forwardRef, useImperativeHandle, useRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Panel as PanelType, Tab } from "@/types";
import { useFullscreenStore, usePanesStore, useWorkspacesStore } from "@/stores";
import { buildBuiltinCommands } from "@/lib/commands/builtinCommands";
import { focusTab } from "@/hooks/useFocusTab";
import { cancelPaneContentFocus } from "@/lib/paneContentFocus";
import type { TabId } from "@/types/ids";
import Panel from "./Panel";
import type { TerminalViewHandle } from "./TerminalView";

vi.mock("./TabBar", () => ({ default: () => <div data-testid="tab-bar" /> }));

vi.mock("@/services/terminalService", () => ({
  terminalService: { killSession: vi.fn(), detachOutput: vi.fn(), detachExit: vi.fn() },
}));

vi.mock("@/services/popupWindowService", () => ({
  popOutTab: vi.fn(),
  isTabPoppedOut: vi.fn(() => false),
  markTabReclaimed: vi.fn(),
  getPoppedTabs: vi.fn(() => []),
}));

/** 测试开关：模拟终端还在 restoring（xterm 未挂载，focus 句柄无效）。 */
const terminalNotReady = new Set<string>();
const xtermFocus = vi.fn();

interface RendererProps {
  tab: Tab;
  onTerminalRef: (leafId: string, ref: TerminalViewHandle | null) => void;
}

const FakeXterm = forwardRef<TerminalViewHandle, { leafId: string }>(function FakeXterm({ leafId }, ref) {
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  useImperativeHandle(ref, () => ({
    focus: () => {
      xtermFocus(leafId);
      if (!terminalNotReady.has(leafId)) textareaRef.current?.focus();
    },
    fit: () => {},
  }), [leafId]);
  return <textarea ref={textareaRef} data-testid={`xterm-${leafId}`} className="xterm-helper-textarea" />;
});

vi.mock("./TabContentRenderer", () => ({
  default: ({ tab, onTerminalRef }: RendererProps) => {
    if (tab.contentType === "agent-chat") {
      return (
        <div>
          <textarea data-testid={`other-input-${tab.id}`} />
          <textarea data-pane-focus-target data-testid={`composer-${tab.id}`} />
        </div>
      );
    }
    const root = tab.terminalRootPane;
    const leaves = root?.type === "split" ? root.children : root ? [root] : [];
    return (
      <div>
        {leaves.map((leaf) => (
          <div key={leaf.id} data-flow-leaf-id={leaf.id}>
            <FakeXterm leafId={leaf.id} ref={(ref) => onTerminalRef(leaf.id, ref)} />
          </div>
        ))}
      </div>
    );
  },
}));

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
}

function terminalTab(id: string, leafIds: string[], activeLeaf = leafIds[0]): Tab {
  const leaves = leafIds.map((leafId) => ({ type: "leaf" as const, id: leafId, sessionId: `sess-${leafId}` }));
  return {
    id,
    title: id,
    contentType: "terminal",
    projectId: "proj-1",
    projectPath: "/tmp/proj",
    sessionId: null,
    terminalRootPane: leaves.length === 1
      ? leaves[0]
      : { type: "split", id: `split-${id}`, direction: "horizontal", sizes: [50, 50], children: leaves },
    activeTerminalPaneId: activeLeaf,
  } as Tab;
}

function chatTab(id: string): Tab {
  return { id, title: id, contentType: "agent-chat", projectId: "p", projectPath: "/tmp/proj", sessionId: null } as Tab;
}

function setup(left: PanelType, right: PanelType) {
  const rootPane = { type: "split", id: "root", direction: "horizontal", sizes: [50, 50], children: [left, right] };
  usePanesStore.setState({
    activePaneId: left.id,
    rootPane,
    layouts: [{ id: "layout-1", name: "L", kind: "normal", rootPane, activePaneId: left.id }],
    currentLayoutId: "layout-1",
    poppedOutTabs: new Set<string>(),
    isTabPoppedOut: () => false,
  } as never);
  const view = render(
    <div>
      <Panel pane={left} />
      <Panel pane={right} />
    </div>,
  );
  // jsdom 无布局：给两个 pane 容器左右并排的几何，供 focus-pane-* 选目标
  view.container.querySelectorAll<HTMLElement>("[data-pane-id]").forEach((el, index) => {
    el.getBoundingClientRect = () => ({
      left: index * 100, right: index * 100 + 100, top: 0, bottom: 100, width: 100, height: 100,
      x: index * 100, y: 0, toJSON: () => ({}),
    }) as DOMRect;
  });
  return view;
}

function runCommand(id: string) {
  const cmd = buildBuiltinCommands().find((item) => item.id === id);
  if (!cmd) throw new Error(`missing command ${id}`);
  act(() => { void cmd.run({}); });
}

const paneOf = (el: Element | null) => el?.closest<HTMLElement>("[data-pane-id]")?.dataset.paneId;

describe("面板切换后的键盘焦点跟随", () => {
  beforeEach(() => {
    useFullscreenStore.setState({ isFullscreen: false, fullscreenPaneId: null } as never);
    useWorkspacesStore.setState({ workspaces: [] } as never);
  });

  afterEach(() => {
    cancelPaneContentFocus();
    terminalNotReady.clear();
    vi.clearAllMocks();
  });

  it("focus-pane-right：焦点落到右侧面板激活 tab 的激活分屏 leaf 的 xterm", async () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = {
      type: "panel", id: "pane-r", tabs: [terminalTab("tr", ["r1", "r2"], "r2")], activeTabId: "tr",
    };
    const view = setup(left, right);
    const leftXterm = view.getByTestId("xterm-leaf-l");
    act(() => leftXterm.focus());

    runCommand("focus-pane-right");

    expect(usePanesStore.getState().activePaneId).toBe("pane-r");
    await waitFor(() => expect(document.activeElement).toBe(view.getByTestId("xterm-r2")));
    expect(xtermFocus).toHaveBeenCalledWith("r2");
    expect(paneOf(document.activeElement)).toBe("pane-r");
  });

  it("目标终端还在 restoring：先让旧终端失焦，xterm 就绪后再落进去", async () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [terminalTab("tr", ["leaf-r"])], activeTabId: "tr" };
    const view = setup(left, right);
    act(() => view.getByTestId("xterm-leaf-l").focus());
    terminalNotReady.add("leaf-r");

    runCommand("focus-pane-right");

    // 挂起期间焦点停在目标 tab 容器上，绝不留在旧面板
    await waitFor(() => expect(paneOf(document.activeElement)).toBe("pane-r"));
    expect(document.activeElement).not.toBe(view.getByTestId("xterm-leaf-l"));
    terminalNotReady.delete("leaf-r");
    await waitFor(() => expect(document.activeElement).toBe(view.getByTestId("xterm-leaf-r")));
  });

  it("Agent Chat tab：聚焦标记的输入框而不是第一个 textarea", async () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [chatTab("chat")], activeTabId: "chat" };
    const view = setup(left, right);
    act(() => view.getByTestId("xterm-leaf-l").focus());

    runCommand("focus-pane-right");

    await waitFor(() => expect(document.activeElement).toBe(view.getByTestId("composer-chat")));
  });

  it("被动激活（直接 setActivePane，如会话恢复/MCP 落位）不抢焦点", async () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [terminalTab("tr", ["leaf-r"])], activeTabId: "tr" };
    const view = setup(left, right);
    const leftXterm = view.getByTestId("xterm-leaf-l");
    act(() => leftXterm.focus());

    act(() => usePanesStore.getState().setActivePane("pane-r"));
    act(() => { focusTab("tr" as TabId); });
    await new Promise((resolve) => setTimeout(resolve, 120));

    expect(document.activeElement).toBe(leftXterm);
    expect(xtermFocus).not.toHaveBeenCalled();
  });

  it("focusTab 带 focusContent 时把焦点带进目标 tab", async () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [terminalTab("tr", ["leaf-r"])], activeTabId: "tr" };
    const view = setup(left, right);
    act(() => view.getByTestId("xterm-leaf-l").focus());

    act(() => { focusTab("tr" as TabId, { focusContent: true }); });

    await waitFor(() => expect(document.activeElement).toBe(view.getByTestId("xterm-leaf-r")));
  });

  it("挂起期间用户点了别处 / 激活面板又变了：放弃，不抛错不回抢", async () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [terminalTab("tr", ["leaf-r"])], activeTabId: "tr" };
    const view = setup(left, right);
    const outside = document.createElement("input");
    document.body.appendChild(outside);
    terminalNotReady.add("leaf-r");

    runCommand("focus-pane-right");
    await waitFor(() => expect(paneOf(document.activeElement)).toBe("pane-r"));
    act(() => {
      outside.dispatchEvent(new Event("pointerdown", { bubbles: true }));
      outside.focus();
    });
    terminalNotReady.delete("leaf-r");
    await new Promise((resolve) => setTimeout(resolve, 150));
    expect(document.activeElement).toBe(outside);

    // 激活面板被切走后，旧请求同样作废
    runCommand("focus-pane-left");
    act(() => usePanesStore.getState().setActivePane("pane-r"));
    await new Promise((resolve) => setTimeout(resolve, 150));
    expect(view.getByTestId("xterm-leaf-l")).not.toBe(document.activeElement);
    outside.remove();
  });
});
