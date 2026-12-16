import { create } from "zustand";
import { persist } from "zustand/middleware";

/**
 * 侧栏视图。`"ssh"` 是「设备」视图（SSH 主机与其他电脑上的 CC-Panes 合并后的唯一入口），
 * 沿用旧 id 以兼容模块偏好、右侧面板与布局作用域里对它的引用。
 */
export type ActivityView = "explorer" | "sessions" | "contacts" | "files" | "ssh" | "process" | "orchestration";

const ACTIVITY_VIEWS: readonly ActivityView[] = ["explorer", "sessions", "contacts", "files", "ssh", "process", "orchestration"];

/** 持久化的旧视图 id → 现视图：0.12.23 前「设备」是独立的 `"devices"` 视图。未知值回到资源管理器。 */
export function normalizeActivityView(value: unknown): ActivityView {
  if (value === "devices") return "ssh";
  return ACTIVITY_VIEWS.includes(value as ActivityView) ? (value as ActivityView) : "explorer";
}
/** 界面插件登记的全屏视图：`plugin:<pluginId>:<viewId>`（web/plugins/PluginViews.tsx）。 */
export type PluginAppViewMode = `plugin:${string}:${string}`;

export function isPluginViewMode(mode: unknown): mode is PluginAppViewMode {
  return typeof mode === "string" && /^plugin:[a-z0-9-]+:[a-z0-9-]+$/.test(mode);
}


export type AppViewMode =
  | PluginAppViewMode
  | "home"
  | "panes"
  | "todo"
  | "selfchat"
  | "files"
  | "providers"
  | "resources"
  | "orchestration";

/**
 * 持久化的 appViewMode → 现模式。只认「首页 / 分屏 / 插件视图」（见 partialize）；其余值——
 * 包括已移出核心的 `"dramaGen"`（短剧制作台，现为插件视图）等旧版本残留、写坏的值——一律回到分屏。
 */
export function normalizePersistedAppViewMode(value: unknown): "home" | "panes" | PluginAppViewMode {
  if (value === "home") return "home";
  return isPluginViewMode(value) ? value : "panes";
}

interface ActivityBarState {
  activeView: ActivityView;
  sidebarVisible: boolean;
  /** 最左图标条显隐：标题栏折叠按钮连同侧栏一起收起；图标条自身折叠面板时保持 true */
  activityBarVisible: boolean;
  appViewMode: AppViewMode;
  orchestrationOverlayOpen: boolean;
  /** 图标栏中段的自定义顺序（图标 id）；空 = 默认顺序。见 lib/activityBarOrder.ts */
  itemOrder: string[];
  setItemOrder: (order: string[]) => void;
  toggleView: (view: ActivityView) => void;
  setSidebarVisible: (visible: boolean) => void;
  toggleSidebar: () => void;
  setAppViewMode: (mode: AppViewMode) => void;
  openOrchestrationOverlay: () => void;
  closeOrchestrationOverlay: () => void;
  toggleOrchestrationOverlay: () => void;
  toggleTodoMode: () => void;
  toggleSelfChatMode: () => void;
  toggleFilesMode: () => void;
  toggleHomeMode: () => void;
  toggleProvidersMode: () => void;
  /** 供应商全屏视图要打开的子页；每次 openProvidersView 递增 seq 让面板重挂到该子页 */
  providersViewRequest: { view: "profiles" | "providers"; seq: number };
  openProvidersView: (view: "profiles" | "providers") => void;
  toggleResourcesMode: () => void;
  /** 插件视图：再点一次回到分屏。 */
  togglePluginView: (mode: PluginAppViewMode) => void;
}

export const useActivityBarStore = create<ActivityBarState>()(
  persist(
    (set, get) => ({
      activeView: "explorer",
      sidebarVisible: true,
      activityBarVisible: true,
      appViewMode: "home",
      orchestrationOverlayOpen: false,
      itemOrder: [],
      setItemOrder: (order) => set({ itemOrder: order }),

      toggleView: (view: ActivityView) => {
        const state = get();
        if (view === "orchestration") {
          set({
            activeView: "orchestration",
            sidebarVisible: false,
            orchestrationOverlayOpen: !state.orchestrationOverlayOpen,
          });
          return;
        }
        // 如果当前在非 panes/files 模式（home/todo/selfchat）→ 退回 panes 并切到该 view
        if (state.appViewMode !== "panes" && state.appViewMode !== "files") {
          set({ appViewMode: "panes", activeView: view, sidebarVisible: true, orchestrationOverlayOpen: false });
          return;
        }
        // 如果切到 files 视图 → 进入 files appViewMode
        if (view === "files") {
          if (state.appViewMode === "files" && state.activeView === "files") {
            // 再次点击 → 退回 panes
            set({ appViewMode: "panes", activeView: "explorer", sidebarVisible: true, orchestrationOverlayOpen: false });
          } else {
            set({ appViewMode: "files", activeView: "files", sidebarVisible: true, orchestrationOverlayOpen: false });
          }
          return;
        }
        // 如果从 files 模式切到其他视图 → 退回 panes
        if (state.appViewMode === "files") {
          set({ appViewMode: "panes", activeView: view, sidebarVisible: true, orchestrationOverlayOpen: false });
          return;
        }
        if (state.activeView === view) {
          // 点击当前视图 → 折叠/展开
          set({ sidebarVisible: !state.sidebarVisible, orchestrationOverlayOpen: false });
        } else {
          // 切换到新视图 → 展开
          set({ activeView: view, sidebarVisible: true, orchestrationOverlayOpen: false });
        }
      },

      setSidebarVisible: (visible: boolean) => set({ sidebarVisible: visible }),

      // 标题栏折叠按钮：侧栏与最左图标条一起收/放
      toggleSidebar: () =>
        set((s) => {
          const next = !s.sidebarVisible;
          return { sidebarVisible: next, activityBarVisible: next };
        }),

      setAppViewMode: (mode: AppViewMode) =>
        set((state) => {
          if (mode === "orchestration") {
            return {
              appViewMode: state.appViewMode === "orchestration" ? "panes" : state.appViewMode,
              activeView: "orchestration",
              sidebarVisible: false,
              orchestrationOverlayOpen: true,
            };
          }
          return { appViewMode: mode, orchestrationOverlayOpen: false };
        }),

      openOrchestrationOverlay: () =>
        set({
          activeView: "orchestration",
          sidebarVisible: false,
          orchestrationOverlayOpen: true,
        }),

      closeOrchestrationOverlay: () =>
        set((state) => ({
          appViewMode: state.appViewMode === "orchestration" ? "panes" : state.appViewMode,
          sidebarVisible: state.activeView === "orchestration" ? false : state.sidebarVisible,
          orchestrationOverlayOpen: false,
        })),

      toggleOrchestrationOverlay: () =>
        set((state) => ({
          activeView: "orchestration",
          sidebarVisible: false,
          orchestrationOverlayOpen: !state.orchestrationOverlayOpen,
        })),

      toggleTodoMode: () =>
        set((s) =>
          s.appViewMode === "todo"
            ? {
                sidebarVisible: !s.sidebarVisible,
                orchestrationOverlayOpen: false,
              }
            : {
                appViewMode: "todo",
                sidebarVisible: true,
                orchestrationOverlayOpen: false,
              },
        ),

      toggleSelfChatMode: () =>
        set((s) => ({
          appViewMode: s.appViewMode === "selfchat" ? "panes" : "selfchat",
          orchestrationOverlayOpen: false,
        })),

      toggleHomeMode: () =>
        set((s) => ({
          appViewMode: s.appViewMode === "home" ? "panes" : "home",
          orchestrationOverlayOpen: false,
        })),

      toggleProvidersMode: () =>
        set((s) => ({
          appViewMode: s.appViewMode === "providers" ? "panes" : "providers",
          orchestrationOverlayOpen: false,
        })),

      providersViewRequest: { view: "profiles", seq: 0 },
      openProvidersView: (view) =>
        set((s) => ({
          appViewMode: "providers",
          orchestrationOverlayOpen: false,
          providersViewRequest: { view, seq: s.providersViewRequest.seq + 1 },
        })),

      // 资源库保留侧栏（放三个子页）；从编排态进入时要把 activeView 还原，否则侧栏不显示。
      toggleResourcesMode: () =>
        set((s) => {
          const leaving = s.appViewMode === "resources";
          return {
            appViewMode: leaving ? "panes" : "resources",
            activeView: s.activeView === "orchestration" ? "explorer" : s.activeView,
            sidebarVisible: true,
            orchestrationOverlayOpen: false,
          };
        }),

      togglePluginView: (mode) =>
        set((s) => ({
          appViewMode: s.appViewMode === mode ? "panes" : mode,
          orchestrationOverlayOpen: false,
        })),

      toggleFilesMode: () =>
        set((s) => {
          if (s.appViewMode === "files") {
            return { appViewMode: "panes", activeView: "explorer", sidebarVisible: true, orchestrationOverlayOpen: false };
          }
          return { appViewMode: "files", activeView: "files" as ActivityView, sidebarVisible: true, orchestrationOverlayOpen: false };
        }),
    }),
    {
      name: "cc-panes-activity-bar",
      partialize: (state) => ({
        activeView: state.activeView,
        sidebarVisible: state.sidebarVisible,
        activityBarVisible: state.activityBarVisible,
        itemOrder: state.itemOrder,
        // 只记「首页 / 分屏 / 插件视图」：下次启动回到上次的工作现场。其余内置全屏模式属于临时任务，
        // 重启后不应再落回去；首次安装没有记录时落在首页。插件视图在插件加载完后若不存在，
        // 由插件运行时退回分屏（usePluginRuntimeStore.fallbackIfViewMissing）。
        appViewMode: state.appViewMode === "home" || isPluginViewMode(state.appViewMode) ? state.appViewMode : "panes",
      }),
      merge: (persistedState, currentState) => {
        const persisted = (persistedState ?? {}) as Partial<ActivityBarState>;
        return {
          ...currentState,
          ...persisted,
          itemOrder: Array.isArray(persisted.itemOrder)
            ? persisted.itemOrder.filter((id): id is string => typeof id === "string")
            : [],
          activeView: persisted.activeView === undefined
            ? currentState.activeView
            : normalizeActivityView(persisted.activeView),
          appViewMode: persisted.appViewMode === undefined
            ? currentState.appViewMode
            : normalizePersistedAppViewMode(persisted.appViewMode),
        };
      },
    }
  )
);
