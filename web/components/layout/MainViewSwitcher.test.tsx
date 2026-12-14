import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import MainViewSwitcher from "./MainViewSwitcher";
import { usePluginRuntimeStore } from "@/plugins/usePluginRuntimeStore";
import type { AppViewMode, ActivityView } from "@/stores/useActivityBarStore";

vi.mock("@/components/Sidebar", () => ({
  default: () => <div data-testid="sidebar" />,
}));
vi.mock("@/components/panes", () => ({
  PaneContainer: () => <div data-testid="pane-container" />,
}));
vi.mock("@/components/panes/StarredPanel", () => ({
  default: () => <div data-testid="starred-panel" />,
}));
vi.mock("@/components/panes/DndPaneProvider", () => ({
  default: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));
vi.mock("@/components/editor/FileEditorPanel", () => ({
  default: () => <div data-testid="file-editor" />,
}));
vi.mock("@/components/todo/TodoManager", () => ({
  default: ({
    children,
  }: {
    children?: (parts: { sidebar: React.ReactNode; content: React.ReactNode }) => React.ReactNode;
  }) => {
    if (!children) return <div data-testid="todo-manager" />;
    return children({
      sidebar: <div data-testid="todo-sidebar" />,
      content: <div data-testid="todo-manager" />,
    });
  },
}));
vi.mock("@/components/selfchat", () => ({
  SelfChatManager: () => <div data-testid="selfchat-manager" />,
}));
vi.mock("@/components/home", () => ({
  HomeDashboard: () => <div data-testid="home-dashboard" />,
  // 首页根：工作台 / 概览二选一，此处只验证 home 层挂载
  HomeRoot: () => <div data-testid="home-dashboard" />,
}));
vi.mock("@/components/workbench/WorkbenchBackground", () => ({
  default: () => null,
}));
vi.mock("@/components/providers", () => ({
  ProvidersPanel: () => <div data-testid="providers-panel" />,
}));
vi.mock("@/components/orchestration/OrchestrationOverlay", () => ({
  default: () => <div data-testid="orchestration-overlay" />,
}));
vi.mock("@/components/layoutbar/LayoutTopBar", () => ({
  default: () => <div data-testid="layout-top-bar" />,
}));
const layoutGroupSync = vi.hoisted(() => vi.fn());
vi.mock("@/components/layoutbar/layoutGroupCommands", () => ({
  useLayoutGroupSync: layoutGroupSync,
}));
vi.mock("@/components/layout/MainWallpaperLayer", () => ({
  default: () => <div data-testid="main-wallpaper-layer" />,
}));

const activityState = vi.hoisted(() => ({
  sidebarVisible: true,
  activeView: "explorer" as ActivityView,
  appViewMode: "panes" as AppViewMode,
  orchestrationOverlayOpen: false,
  providersViewRequest: { view: "profiles" as const, seq: 0 },
  closeOrchestrationOverlay: () => {},
  setAppViewMode: (mode: AppViewMode) => {
    activityState.appViewMode = mode;
  },
}));

const layoutUiState = vi.hoisted(() => ({
  switcherMode: "corner" as "corner" | "topbar",
  setSwitcherMode: () => {},
}));

const panesState = vi.hoisted(() => ({
  rootPane: { type: "panel", id: "root", tabs: [], activeTabId: null },
  layouts: [
    { id: "l1", kind: "normal", rootPane: { type: "panel", id: "root", tabs: [], activeTabId: null } },
  ],
  currentLayoutId: "l1",
}));

const wallpaperState = vi.hoisted(() => ({
  resolved: null as unknown,
  assetUrl: null as string | null,
}));

const themeState = vi.hoisted(() => ({
  isDark: true,
}));

// 实验功能门禁：默认按「已勾选」跑既有用例，单独的用例把它关掉验证兜底。
const experimentalState = vi.hoisted(() => ({
  skillMarket: true,
}));

vi.mock("@/hooks/useExperimentalFeature", () => ({
  useExperimentalFeature: (id: keyof typeof experimentalState) => experimentalState[id],
  experimentalFeatureEnabled: (id: keyof typeof experimentalState) => experimentalState[id],
}));

vi.mock("@/stores", () => ({
  usePanesStore: (selector: (s: typeof panesState) => unknown) => selector(panesState),
  useActivityBarStore: (selector: (s: typeof activityState) => unknown) => selector(activityState),
  useLayoutUiStore: (selector: (s: typeof layoutUiState) => unknown) => selector(layoutUiState),
  useWallpaperStore: (selector: (s: typeof wallpaperState) => unknown) => selector(wallpaperState),
  useThemeStore: (selector: (s: typeof themeState) => unknown) => selector(themeState),
}));

function setMode(mode: AppViewMode, overrides: Partial<typeof activityState> = {}) {
  activityState.appViewMode = mode;
  activityState.sidebarVisible = true;
  activityState.activeView = "explorer";
  activityState.orchestrationOverlayOpen = false;
  Object.assign(activityState, overrides);
}

function renderSwitcher() {
  return render(<MainViewSwitcher onOpenTerminal={() => {}} />);
}

function mainViewLayer(testId: string, view: string) {
  return screen.getByTestId(testId).closest(`[data-main-view='${view}']`) as HTMLElement;
}

function expectLayerActive(layer: HTMLElement, active: boolean) {
  expect(layer.hasAttribute("inert")).toBe(!active);
  expect(layer).toHaveAttribute("aria-hidden", String(!active));
}

const normalLayouts = () => [
  { id: "l1", kind: "normal", rootPane: panesState.rootPane },
];

describe("MainViewSwitcher 覆盖全部 appViewMode", () => {
  beforeEach(() => {
    setMode("panes");
    wallpaperState.resolved = null;
    wallpaperState.assetUrl = null;
    experimentalState.skillMarket = true;
    panesState.layouts = normalLayouts();
  });

  it("keep-alive：切走隐藏不卸载（inert + aria-hidden），切回即显示；未访问过的模式不挂载", () => {
    setMode("home");
    const { rerender } = renderSwitcher();
    const homeLayer = mainViewLayer("home-dashboard", "home");
    expect(homeLayer).toBeVisible();
    expectLayerActive(homeLayer, true);
    // 未访问过 todo：不应挂载
    expect(screen.queryByTestId("todo-manager")).toBeNull();

    // 切到 panes：直接切换无转场，当帧新层即可见；home 保持挂载但隐藏，
    // inert 使隐藏子树不可聚焦/不可命中（aria-hidden 焦点告警修复）
    setMode("panes");
    rerender(<MainViewSwitcher onOpenTerminal={() => {}} />);
    const panesLayer = mainViewLayer("pane-container", "panes");
    expect(screen.getByTestId("pane-container")).toBeVisible();
    expect(screen.getByTestId("home-dashboard")).not.toBeVisible();
    expectLayerActive(homeLayer, false);
    expectLayerActive(panesLayer, true);

    // 切回 home：同一实例重新显示，panes（含终端）保持挂载并转入 inert
    setMode("home");
    rerender(<MainViewSwitcher onOpenTerminal={() => {}} />);
    expect(screen.getByTestId("home-dashboard")).toBeVisible();
    expect(screen.getByTestId("pane-container")).not.toBeVisible();
    expect(screen.getAllByTestId("home-dashboard")).toHaveLength(1);
    expectLayerActive(homeLayer, true);
    expectLayerActive(panesLayer, false);
  });

  it.each([
    ["home", "home-dashboard"],
    ["selfchat", "selfchat-manager"],
    ["providers", "providers-panel"],
  ] as const)("%s → 全屏渲染 %s，不带 Sidebar", (mode, testId) => {
    setMode(mode);
    renderSwitcher();
    expect(screen.getByTestId(testId)).toBeVisible();
    expect(screen.queryByTestId("sidebar")).toBeNull();
  });

  it("todo → 共享侧栏中的任务列表 + Todo 主内容", () => {
    setMode("todo");
    renderSwitcher();
    expect(screen.getByTestId("todo-sidebar")).toBeVisible();
    expect(screen.getByTestId("todo-manager")).toBeVisible();
    expect(screen.queryByTestId("sidebar")).toBeNull();
  });

  it("panes 与 todo 切换时复用同一个展开状态的侧栏过渡容器", () => {
    setMode("panes");
    const { rerender } = renderSwitcher();
    const regularSidebar = screen.getByTestId("sidebar");
    const transition = regularSidebar.parentElement?.parentElement;

    setMode("todo");
    rerender(<MainViewSwitcher onOpenTerminal={() => {}} />);

    const todoSidebar = screen.getByTestId("todo-sidebar");
    expect(todoSidebar.parentElement?.parentElement).toBe(transition);
  });

  it("files → Sidebar + FileEditorPanel 组合", async () => {
    setMode("files", { activeView: "files" });
    renderSwitcher();
    expect(screen.getByTestId("sidebar")).toBeInTheDocument();
    expect(await screen.findByTestId("file-editor")).toBeVisible();
  });

  it("panes → Sidebar + PaneContainer，隐藏侧栏时只剩面板", () => {
    setMode("panes");
    const { unmount } = renderSwitcher();
    expect(screen.getByTestId("sidebar")).toBeInTheDocument();
    expect(screen.getByTestId("pane-container")).toBeInTheDocument();
    expect(screen.queryByTestId("orchestration-overlay")).toBeNull();
    unmount();

    setMode("panes", { sidebarVisible: false });
    renderSwitcher();
    expect(screen.queryByTestId("sidebar")).toBeNull();
    expect(screen.getByTestId("pane-container")).toBeInTheDocument();
  });

  it("orchestration → panes 兼容态 + overlay，且不渲染 Sidebar", async () => {
    setMode("orchestration", { activeView: "orchestration", sidebarVisible: false });
    renderSwitcher();
    expect(screen.getByTestId("pane-container")).toBeInTheDocument();
    expect(await screen.findByTestId("orchestration-overlay")).toBeInTheDocument();
    expect(screen.queryByTestId("sidebar")).toBeNull();
  });

  it("starred 布局渲染 StarredPanel", () => {
    setMode("panes");
    panesState.layouts = [
      { id: "l1", kind: "starred", rootPane: panesState.rootPane },
    ];
    renderSwitcher();
    expect(screen.getByTestId("starred-panel")).toBeInTheDocument();
  });

  it("多布局启动时只挂当前布局的分屏树，其余布局与星标页未访问不挂载（issue #43）", () => {
    setMode("panes");
    panesState.layouts = [
      { id: "l1", kind: "normal", rootPane: panesState.rootPane },
      { id: "l2", kind: "normal", rootPane: { type: "panel", id: "p2", tabs: [], activeTabId: null } },
      { id: "l3", kind: "starred", rootPane: panesState.rootPane },
    ];
    renderSwitcher();
    expect(screen.getAllByTestId("pane-container")).toHaveLength(1);
    expect(screen.queryByTestId("starred-panel")).toBeNull();
  });

  it("布局切换器双模式：corner 不渲染布局条，topbar 在 panes 区渲染 LayoutTopBar", () => {
    setMode("panes");
    layoutUiState.switcherMode = "corner";
    const { rerender } = renderSwitcher();
    expect(screen.queryByTestId("layout-top-bar")).toBeNull();

    layoutUiState.switcherMode = "topbar";
    rerender(<MainViewSwitcher onOpenTerminal={() => {}} />);
    expect(screen.getByTestId("layout-top-bar")).toBeInTheDocument();

    // 非 panes 视图不渲染布局条
    setMode("home");
    rerender(<MainViewSwitcher onOpenTerminal={() => {}} />);
    expect(screen.getByTestId("layout-top-bar")).not.toBeVisible();
    layoutUiState.switcherMode = "corner";
  });

  // 分组同步（播种、自动入组、删除对账）不能只在布局条挂载时跑：corner 模式也要维护
  // 原始顺序与分组，否则切回 topbar 时分组与 corner 面板的序号对不上。
  it("corner 模式下也挂载布局分组同步", () => {
    setMode("panes");
    layoutUiState.switcherMode = "corner";
    layoutGroupSync.mockClear();
    renderSwitcher();
    expect(screen.queryByTestId("layout-top-bar")).toBeNull();
    expect(layoutGroupSync).toHaveBeenCalled();
  });

  it("壁纸激活时面板底覆盖为半透明 color-mix 垫层而非全透明（暗色 62%）", () => {
    setMode("panes");
    wallpaperState.resolved = { kind: "image", glassBlur: 8, dim: 0.35, opacity: 1 };
    wallpaperState.assetUrl = "asset://wallpaper.png";
    themeState.isDark = true;
    renderSwitcher();

    const style = screen.getByTestId("main-wallpaper-layer").parentElement?.getAttribute("style") ?? "";
    // 半透明垫层：保留面板底色 62%，只透 38% 给壁纸（全透明会让亮壁纸压过终端文字）
    expect(style).toMatch(/--app-panel-bg-effective:\s*color-mix\(/);
    expect(style).toContain("var(--app-panel-bg) 62%, transparent");
    expect(style).not.toMatch(/--app-panel-bg-effective:\s*transparent\b/);
    // 玻璃模糊 token 仍由壁纸设置接管
    expect(style).toMatch(/--app-glass-blur:\s*8px/);
    expect(style).toMatch(/--app-pane-backdrop:\s*blur\(8px\)/);
  });

  it("浅色主题下垫层提浓到 80%，避免壁纸被洗成残影", () => {
    setMode("panes");
    wallpaperState.resolved = { kind: "image", glassBlur: 8, dim: 0.35, opacity: 1 };
    wallpaperState.assetUrl = "asset://wallpaper.png";
    themeState.isDark = false;
    renderSwitcher();

    const style = screen.getByTestId("main-wallpaper-layer").parentElement?.getAttribute("style") ?? "";
    expect(style).toContain("var(--app-panel-bg) 80%, transparent");
    expect(style).not.toContain("var(--app-panel-bg) 62%, transparent");
  });

  it("壁纸未激活时不覆盖 effective token", () => {
    setMode("panes");
    renderSwitcher();
    const style = screen.getByTestId("main-wallpaper-layer").parentElement?.getAttribute("style") ?? "";
    expect(style).not.toContain("--app-panel-bg-effective");
    expect(style).not.toContain("--app-glass-blur");
    // 没有壁纸时窗格不挂 backdrop-filter（Panel 回落到 none）
    expect(style).not.toContain("--app-pane-backdrop");
  });

  it("插件背景生效时隐藏装饰光斑（--app-orbs-opacity: 0），撤销后恢复", () => {
    setMode("panes");
    const orbs = () => document.documentElement.style.getPropertyValue("--app-orbs-opacity");
    try {
      act(() => usePluginRuntimeStore.setState({ backdrops: { lw: { glassBlur: 8, terminalOpacity: 0.5 } } }));
      renderSwitcher();
      expect(orbs()).toBe("0");
      act(() => usePluginRuntimeStore.setState({ backdrops: {} }));
      expect(orbs()).toBe("");
    } finally {
      usePluginRuntimeStore.setState({ backdrops: {} });
      document.documentElement.style.removeProperty("--app-orbs-opacity");
    }
  });

  it("仅在系统材质生效且无壁纸时给 panes 根节点打 data-material-glass", () => {
    setMode("panes");
    const panesLayer = () => screen.getByTestId("main-wallpaper-layer").parentElement as HTMLElement;
    try {
      const { unmount } = renderSwitcher();
      expect(panesLayer()).not.toHaveAttribute("data-material-glass");
      unmount();

      document.documentElement.dataset.material = "on";
      const second = renderSwitcher();
      expect(panesLayer()).toHaveAttribute("data-material-glass");
      second.unmount();

      wallpaperState.resolved = { kind: "image", glassBlur: 8, dim: 0.35, opacity: 1 };
      wallpaperState.assetUrl = "asset://wallpaper.png";
      renderSwitcher();
      expect(panesLayer()).not.toHaveAttribute("data-material-glass");
    } finally {
      delete document.documentElement.dataset.material;
    }
  });
});

describe("亮色壁纸终端区纯色垫层（脏交界修复）", () => {
  const terminalTab = {
    id: "t1",
    title: "zsh",
    contentType: "terminal",
    projectId: "p1",
    projectPath: "/proj",
    sessionId: null,
  };

  function useTerminalLayout() {
    panesState.rootPane = {
      type: "panel",
      id: "root",
      tabs: [terminalTab],
      activeTabId: "t1",
    } as unknown as typeof panesState.rootPane;
  }

  function useEmptyLayout() {
    panesState.rootPane = {
      type: "panel",
      id: "root",
      tabs: [],
      activeTabId: null,
    } as unknown as typeof panesState.rootPane;
  }

  function useWallpaper(terminalOpacity = 1) {
    wallpaperState.resolved = {
      kind: "image",
      glassBlur: 8,
      dim: 0.35,
      opacity: 1,
      terminalOpacity,
    };
    wallpaperState.assetUrl = "asset://wallpaper.png";
  }

  function renderAndGetUnderlay() {
    renderSwitcher();
    const panesLayer = screen.getByTestId("main-wallpaper-layer").parentElement as HTMLElement;
    return panesLayer.querySelector("[data-terminal-solid-underlay]") as HTMLElement;
  }

  beforeEach(() => {
    setMode("panes");
    themeState.isDark = false;
    useEmptyLayout();
    useWallpaper(1);
  });

  afterEach(() => {
    useEmptyLayout();
    themeState.isDark = true;
  });

  it("亮色 + 终端主导布局：垫层激活垫纯色 panel 底，effective token 仍保持 80% 半透明", () => {
    useTerminalLayout();
    const underlay = renderAndGetUnderlay();

    expect(underlay).toHaveAttribute("data-active", "true");
    expect(underlay.style.opacity).toBe("1");
    // 禁裸 hex：纯色底只能引用现有 --app-panel-bg token
    expect(underlay.style.background).toBe("var(--app-panel-bg)");

    // token 不换：内容区 80% color-mix 落在纯色垫上复合为 100% panel 色
    const panesStyle = (underlay.parentElement as HTMLElement).getAttribute("style") ?? "";
    expect(panesStyle).toContain("var(--app-panel-bg) 80%, transparent");
  });

  it("亮色 + 无终端的空布局：垫层关闭，空态继续透壁纸", () => {
    const underlay = renderAndGetUnderlay();
    expect(underlay).toHaveAttribute("data-active", "false");
    expect(underlay.style.opacity).toBe("0");
  });

  it("暗色 + 终端主导：垫层关闭，暗色 62% 现状不动", () => {
    themeState.isDark = true;
    useTerminalLayout();
    const underlay = renderAndGetUnderlay();
    expect(underlay).toHaveAttribute("data-active", "false");
  });

  it("terminalOpacity<1（默认 0.85 半透明终端）时也垫：xterm 白底与纯色垫混合，壁纸不再透出", () => {
    useTerminalLayout();
    useWallpaper(0.6);
    const underlay = renderAndGetUnderlay();
    expect(underlay).toHaveAttribute("data-active", "true");
  });

  it("壁纸未激活时不垫", () => {
    useTerminalLayout();
    wallpaperState.resolved = null;
    wallpaperState.assetUrl = null;
    const underlay = renderAndGetUnderlay();
    expect(underlay).toHaveAttribute("data-active", "false");
    expect(underlay.style.opacity).toBe("0");
  });
});
