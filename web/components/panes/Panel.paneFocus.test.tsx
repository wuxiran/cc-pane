// 键盘切面板 / 主动跳转后的焦点跟随（lib/paneContentFocus）：
// 真实 Panel（data-pane-tab-id + 终端聚焦器注册）+ 真实 focus-pane-* 命令 + 真实 focusTab，
// 只把 TabContentRenderer 换成带 xterm 替身的极简 DOM（focus 句柄聚焦 leaf 内 textarea）。
import "@/i18n";
import { act, render, waitFor } from "@testing-library/react";
import { forwardRef, useImperativeHandle, useRef, useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Panel as PanelType, Tab } from "@/types";
import { useFullscreenStore, usePanesStore, useWorkspacesStore } from "@/stores";
import { buildBuiltinCommands } from "@/lib/commands/builtinCommands";
import { focusTab } from "@/hooks/useFocusTab";
import {
  cancelPaneContentFocus,
  MODAL_SELECTOR,
  preventCloseAutoFocusForPaneFocus,
  requestPaneContentFocus,
} from "@/lib/paneContentFocus";
import type { TabId } from "@/types/ids";
import Panel from "./Panel";
import type { TerminalViewHandle } from "./TerminalView";

// 标签栏替身带一个输入框：模拟「面板内、tab 内容外」的可编辑元素（如标签重命名框）
vi.mock("./TabBar", () => ({
  default: ({ paneId }: { paneId: string }) => (
    <div data-testid="tab-bar"><input data-testid={`tabbar-input-${paneId}`} /></div>
  ),
}));

// 空态的启动动作依赖启动历史等 store，与焦点无关
vi.mock("./PanelEmptyActions", () => ({ default: () => null }));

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

/** 测试开关：模拟懒加载 tab 还在 Suspense 占位（内容未挂载）。 */
const loadingTabs = new Set<string>();
const loadingListeners = new Set<() => void>();
function setTabLoading(tabId: string, loading: boolean) {
  if (loading) loadingTabs.add(tabId);
  else loadingTabs.delete(tabId);
  loadingListeners.forEach((listener) => listener());
}
function subscribeLoading(listener: () => void) {
  loadingListeners.add(listener);
  return () => { loadingListeners.delete(listener); };
}

function LazyEditor({ tabId }: { tabId: string }) {
  const loading = useSyncExternalStore(subscribeLoading, () => loadingTabs.has(tabId));
  if (loading) return <div data-pane-content-loading>Loading...</div>;
  return <textarea data-testid={`editor-${tabId}`} />;
}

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
    if (tab.contentType === "editor") return <LazyEditor tabId={tab.id} />;
    // 已挂载但没有可聚焦主体（弹出占位页 / Chat 只读回看之类）
    if (tab.contentType === "browser") return <div data-testid={`plain-${tab.id}`}>no subject</div>;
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

function editorTab(id: string): Tab {
  return { id, title: id, contentType: "editor", projectId: "p", projectPath: "/tmp/proj", sessionId: null } as Tab;
}

function plainTab(id: string): Tab {
  return { id, title: id, contentType: "browser", projectId: "p", projectPath: "/tmp/proj", sessionId: null } as Tab;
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
    vi.useRealTimers();
    terminalNotReady.clear();
    loadingTabs.clear();
    document.querySelectorAll("[data-test-extra]").forEach((el) => el.remove());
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

  it("目标内容还没挂载（Suspense 占位）：先让旧终端失焦，挂载后再落进去", async () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [editorTab("ed")], activeTabId: "ed" };
    setTabLoading("ed", true);
    const view = setup(left, right);
    act(() => view.getByTestId("xterm-leaf-l").focus());

    runCommand("focus-pane-right");

    // 挂起期间焦点停在目标 tab 容器上，绝不留在旧面板
    await waitFor(() => expect(paneOf(document.activeElement)).toBe("pane-r"));
    expect(document.activeElement).not.toBe(view.getByTestId("xterm-leaf-l"));
    act(() => setTabLoading("ed", false));
    await waitFor(() => expect(document.activeElement).toBe(view.getByTestId("editor-ed")));
  });

  it("Agent Chat tab：聚焦标记的输入框而不是第一个 textarea", async () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [chatTab("chat")], activeTabId: "chat" };
    const view = setup(left, right);
    act(() => view.getByTestId("xterm-leaf-l").focus());

    runCommand("focus-pane-right");

    await waitFor(() => expect(document.activeElement).toBe(view.getByTestId("composer-chat")));
  });

  it("被动激活（直接 setActivePane，如会话恢复/MCP 落位）不抢焦点", () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [terminalTab("tr", ["leaf-r"])], activeTabId: "tr" };
    const view = setup(left, right);
    const leftXterm = view.getByTestId("xterm-leaf-l");
    act(() => leftXterm.focus());
    useFakeFocusTimers();

    act(() => usePanesStore.getState().setActivePane("pane-r"));
    act(() => { focusTab("tr" as TabId); });
    advance(500);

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

  it("挂起期间用户点了别处 / 激活面板又变了：放弃，不抛错不回抢", () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [editorTab("ed")], activeTabId: "ed" };
    setTabLoading("ed", true);
    const view = setup(left, right);
    const outside = extraInput();
    useFakeFocusTimers();

    runCommand("focus-pane-right");
    advance(20);
    expect(paneOf(document.activeElement)).toBe("pane-r");
    act(() => {
      outside.dispatchEvent(new Event("pointerdown", { bubbles: true }));
      outside.focus();
    });
    act(() => setTabLoading("ed", false));
    advance(500);
    expect(document.activeElement).toBe(outside);

    // 激活面板被切走后，旧请求同样作废
    act(() => setTabLoading("ed", true));
    act(() => usePanesStore.getState().setActivePane("pane-r"));
    act(() => outside.focus());
    runCommand("focus-pane-left");
    act(() => usePanesStore.getState().setActivePane("pane-r"));
    advance(500);
    expect(view.getByTestId("xterm-leaf-l")).not.toBe(document.activeElement);
  });

  it("已挂载但没有可聚焦主体的 tab：只聚焦一次 tab 容器，之后不反复抢", () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [plainTab("pl")], activeTabId: "pl" };
    const view = setup(left, right);
    act(() => view.getByTestId("xterm-leaf-l").focus());
    const tabEl = view.getByTestId("plain-pl").closest<HTMLElement>("[data-pane-tab-id]")!;
    const focusSpy = vi.spyOn(tabEl, "focus");
    useFakeFocusTimers();

    runCommand("focus-pane-right");
    advance(20);
    expect(document.activeElement).toBe(tabEl);

    // 焦点掉回 body（无 focusin，不会触发取消）：请求已结束，3 秒内不会再抢回来
    act(() => tabEl.blur());
    advance(3500);
    expect(document.activeElement).toBe(document.body);
    expect(focusSpy).toHaveBeenCalledTimes(1);
  });

  it("面板内 tab 外点击 / 输入框获焦后不再被拽回", () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [editorTab("ed")], activeTabId: "ed" };
    setTabLoading("ed", true);
    const view = setup(left, right);
    const tabbarInput = view.getByTestId("tabbar-input-pane-r");
    useFakeFocusTimers();

    // 点击：标签栏输入框在目标面板内，但指针按下即视为用户接管
    runCommand("focus-pane-right");
    advance(20);
    act(() => {
      tabbarInput.dispatchEvent(new Event("pointerdown", { bubbles: true }));
      tabbarInput.focus();
    });
    act(() => setTabLoading("ed", false));
    advance(500);
    expect(document.activeElement).toBe(tabbarInput);

    // 键盘：焦点直接进了面板内 tab 外的输入框（无指针），同样放弃
    act(() => setTabLoading("ed", true));
    act(() => view.getByTestId("xterm-leaf-l").focus());
    act(() => usePanesStore.getState().setActivePane("pane-l"));
    runCommand("focus-pane-right");
    advance(20);
    act(() => tabbarInput.focus());
    act(() => setTabLoading("ed", false));
    advance(500);
    expect(document.activeElement).toBe(tabbarInput);
  });

  it("目标范围外的按键取消挂起请求", () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [editorTab("ed")], activeTabId: "ed" };
    setTabLoading("ed", true);
    const view = setup(left, right);
    useFakeFocusTimers();

    runCommand("focus-pane-right");
    advance(20);
    act(() => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true })); });
    act(() => setTabLoading("ed", false));
    advance(500);
    expect(document.activeElement).not.toBe(view.getByTestId("editor-ed"));
  });

  it("焦点在目标面板外打开的 Radix 对话框（data-state=open、无 aria-modal）里：不抢", () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [terminalTab("tr", ["leaf-r"])], activeTabId: "tr" };
    setup(left, right);
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    dialog.setAttribute("data-state", "open");
    dialog.setAttribute("data-test-extra", "");
    const input = document.createElement("input");
    dialog.appendChild(input);
    document.body.appendChild(dialog);
    expect(dialog.matches(MODAL_SELECTOR)).toBe(true);
    act(() => input.focus());
    useFakeFocusTimers();

    act(() => { requestPaneContentFocus("pane-l"); });
    act(() => usePanesStore.getState().setActivePane("pane-l"));
    advance(500);

    expect(document.activeElement).toBe(input);
    expect(xtermFocus).not.toHaveBeenCalled();
  });

  it("目标面板没有 tab：聚焦空态容器", async () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right = { type: "panel", id: "pane-r", tabs: [], activeTabId: null } as unknown as PanelType;
    const view = setup(left, right);
    act(() => view.getByTestId("xterm-leaf-l").focus());

    runCommand("focus-pane-right");

    await waitFor(() => expect(document.activeElement?.hasAttribute("data-pane-empty-state")).toBe(true));
    expect(paneOf(document.activeElement)).toBe("pane-r");
  });

  it("不带 focusContent 的 focusTab 作废此前挂起的内容聚焦请求", () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [editorTab("ed")], activeTabId: "ed" };
    setTabLoading("ed", true);
    const view = setup(left, right);
    useFakeFocusTimers();

    act(() => { focusTab("ed" as TabId, { focusContent: true }); });
    advance(20);
    act(() => { focusTab("ed" as TabId); });
    act(() => setTabLoading("ed", false));
    advance(500);

    expect(document.activeElement).not.toBe(view.getByTestId("editor-ed"));
  });

  it("弹层关闭归还焦点：只在发起了内容聚焦时阻止", () => {
    const left: PanelType = { type: "panel", id: "pane-l", tabs: [terminalTab("tl", ["leaf-l"])], activeTabId: "tl" };
    const right: PanelType = { type: "panel", id: "pane-r", tabs: [editorTab("ed")], activeTabId: "ed" };
    setup(left, right);
    useFakeFocusTimers();
    advance(5000);

    const idle = new Event("focusOutside", { cancelable: true });
    preventCloseAutoFocusForPaneFocus(idle);
    expect(idle.defaultPrevented).toBe(false);

    act(() => { focusTab("ed" as TabId, { switchAppView: true, focusContent: true }); });
    const closing = new Event("focusOutside", { cancelable: true });
    preventCloseAutoFocusForPaneFocus(closing);
    expect(closing.defaultPrevented).toBe(true);
  });
});

function useFakeFocusTimers() {
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout", "requestAnimationFrame", "cancelAnimationFrame", "Date"],
  });
}

function advance(ms: number) {
  act(() => { vi.advanceTimersByTime(ms); });
}

function extraInput(): HTMLInputElement {
  const input = document.createElement("input");
  input.setAttribute("data-test-extra", "");
  document.body.appendChild(input);
  return input;
}
