import { describe, it, expect, beforeEach } from "vitest";
import { normalizeActivityView, normalizePersistedAppViewMode, useActivityBarStore } from "./useActivityBarStore";

function reset() {
  useActivityBarStore.setState({
    activeView: "explorer",
    sidebarVisible: true,
    activityBarVisible: true,
    appViewMode: "home",
    orchestrationOverlayOpen: false,
  });
}

describe("useActivityBarStore", () => {
  beforeEach(() => {
    reset();
  });

  describe("旧视图迁移（SSH 机器与设备合并）", () => {
    it("持久化的 devices / ssh 都落到合并后的设备视图", () => {
      expect(normalizeActivityView("devices")).toBe("ssh");
      expect(normalizeActivityView("ssh")).toBe("ssh");
      expect(normalizeActivityView("explorer")).toBe("explorer");
      expect(normalizeActivityView("bogus")).toBe("explorer");
      expect(normalizeActivityView(undefined)).toBe("explorer");
    });

    it("rehydrate 时把老用户存的 devices 改写成 ssh", async () => {
      localStorage.setItem("cc-panes-activity-bar", JSON.stringify({
        state: { activeView: "devices", sidebarVisible: true, activityBarVisible: true, appViewMode: "panes" },
        version: 0,
      }));
      await useActivityBarStore.persist.rehydrate();
      expect(useActivityBarStore.getState().activeView).toBe("ssh");
      expect(useActivityBarStore.getState().appViewMode).toBe("panes");
      localStorage.removeItem("cc-panes-activity-bar");
    });

    it("持久化的 appViewMode 只认 home / 插件视图，其余（含已移出核心的 dramaGen）回到 panes", () => {
      expect(normalizePersistedAppViewMode("home")).toBe("home");
      expect(normalizePersistedAppViewMode("panes")).toBe("panes");
      expect(normalizePersistedAppViewMode("plugin:drama-studio:main")).toBe("plugin:drama-studio:main");
      expect(normalizePersistedAppViewMode("plugin:../x")).toBe("panes");
      expect(normalizePersistedAppViewMode("dramaGen")).toBe("panes");
      expect(normalizePersistedAppViewMode("bogus")).toBe("panes");
    });

    it("rehydrate 时把旧版本残留的 dramaGen 改写成 panes", async () => {
      localStorage.setItem("cc-panes-activity-bar", JSON.stringify({
        state: { activeView: "explorer", sidebarVisible: true, activityBarVisible: true, appViewMode: "dramaGen" },
        version: 0,
      }));
      await useActivityBarStore.persist.rehydrate();
      expect(useActivityBarStore.getState().appViewMode).toBe("panes");
      localStorage.removeItem("cc-panes-activity-bar");
    });
  });

  describe("初始状态", () => {
    it("应有正确的默认值", () => {
      const s = useActivityBarStore.getState();
      expect(s.activeView).toBe("explorer");
      expect(s.sidebarVisible).toBe(true);
      expect(s.appViewMode).toBe("home");
      expect(s.orchestrationOverlayOpen).toBe(false);
    });
  });

  describe("toggleView", () => {
    it("传 orchestration 时应打开编排覆盖层并隐藏侧栏", () => {
      useActivityBarStore.getState().toggleView("orchestration");

      const s = useActivityBarStore.getState();
      expect(s.activeView).toBe("orchestration");
      expect(s.sidebarVisible).toBe(false);
      expect(s.orchestrationOverlayOpen).toBe(true);
    });

    it("再次传 orchestration 时应关闭覆盖层", () => {
      useActivityBarStore.setState({
        activeView: "orchestration",
        sidebarVisible: false,
        orchestrationOverlayOpen: true,
      });

      useActivityBarStore.getState().toggleView("orchestration");

      expect(useActivityBarStore.getState().orchestrationOverlayOpen).toBe(false);
    });

    it("从 home 模式点击视图时应退回 panes 并切到该视图", () => {
      // 初始 appViewMode = home
      useActivityBarStore.getState().toggleView("sessions");

      const s = useActivityBarStore.getState();
      expect(s.appViewMode).toBe("panes");
      expect(s.activeView).toBe("sessions");
      expect(s.sidebarVisible).toBe(true);
      expect(s.orchestrationOverlayOpen).toBe(false);
    });

    it("在 panes 模式下点击当前视图应折叠侧栏", () => {
      useActivityBarStore.setState({
        appViewMode: "panes",
        activeView: "explorer",
        sidebarVisible: true,
      });

      useActivityBarStore.getState().toggleView("explorer");

      expect(useActivityBarStore.getState().sidebarVisible).toBe(false);
    });

    it("在 panes 模式下再次点击已折叠的当前视图应展开侧栏", () => {
      useActivityBarStore.setState({
        appViewMode: "panes",
        activeView: "explorer",
        sidebarVisible: false,
      });

      useActivityBarStore.getState().toggleView("explorer");

      expect(useActivityBarStore.getState().sidebarVisible).toBe(true);
    });

    it("在 panes 模式下切换到新视图应展开侧栏", () => {
      useActivityBarStore.setState({
        appViewMode: "panes",
        activeView: "explorer",
        sidebarVisible: false,
      });

      useActivityBarStore.getState().toggleView("sessions");

      const s = useActivityBarStore.getState();
      expect(s.activeView).toBe("sessions");
      expect(s.sidebarVisible).toBe(true);
    });

    it("在 panes 模式下点击 files 应进入 files 模式", () => {
      useActivityBarStore.setState({
        appViewMode: "panes",
        activeView: "explorer",
        sidebarVisible: true,
      });

      useActivityBarStore.getState().toggleView("files");

      const s = useActivityBarStore.getState();
      expect(s.appViewMode).toBe("files");
      expect(s.activeView).toBe("files");
      expect(s.sidebarVisible).toBe(true);
    });

    it("在 files 模式下再次点击 files 应退回 panes", () => {
      useActivityBarStore.setState({
        appViewMode: "files",
        activeView: "files",
        sidebarVisible: true,
      });

      useActivityBarStore.getState().toggleView("files");

      const s = useActivityBarStore.getState();
      expect(s.appViewMode).toBe("panes");
      expect(s.activeView).toBe("explorer");
    });

    it("在 files 模式下切到其他视图应退回 panes 并切换视图", () => {
      useActivityBarStore.setState({
        appViewMode: "files",
        activeView: "files",
        sidebarVisible: true,
      });

      useActivityBarStore.getState().toggleView("sessions");

      const s = useActivityBarStore.getState();
      expect(s.appViewMode).toBe("panes");
      expect(s.activeView).toBe("sessions");
    });
  });

  describe("setSidebarVisible / toggleSidebar", () => {
    it("setSidebarVisible 应设置可见性", () => {
      useActivityBarStore.getState().setSidebarVisible(false);
      expect(useActivityBarStore.getState().sidebarVisible).toBe(false);
    });

    it("toggleSidebar 应连同最左图标条一起收/放", () => {
      useActivityBarStore.setState({ sidebarVisible: true, activityBarVisible: true });
      useActivityBarStore.getState().toggleSidebar();
      let s = useActivityBarStore.getState();
      expect(s.sidebarVisible).toBe(false);
      expect(s.activityBarVisible).toBe(false);
      useActivityBarStore.getState().toggleSidebar();
      s = useActivityBarStore.getState();
      expect(s.sidebarVisible).toBe(true);
      expect(s.activityBarVisible).toBe(true);
    });

    it("图标条自身折叠面板(setSidebarVisible)不影响图标条显隐", () => {
      useActivityBarStore.getState().setSidebarVisible(false);
      expect(useActivityBarStore.getState().activityBarVisible).toBe(true);
    });
  });

  describe("setAppViewMode", () => {
    it("设置普通模式应更新 appViewMode 并关闭覆盖层", () => {
      useActivityBarStore.setState({ orchestrationOverlayOpen: true });

      useActivityBarStore.getState().setAppViewMode("todo");

      const s = useActivityBarStore.getState();
      expect(s.appViewMode).toBe("todo");
      expect(s.orchestrationOverlayOpen).toBe(false);
    });

    it("设置 orchestration 时应打开覆盖层且保留原 appViewMode", () => {
      useActivityBarStore.setState({ appViewMode: "panes" });

      useActivityBarStore.getState().setAppViewMode("orchestration");

      const s = useActivityBarStore.getState();
      expect(s.appViewMode).toBe("panes");
      expect(s.activeView).toBe("orchestration");
      expect(s.sidebarVisible).toBe(false);
      expect(s.orchestrationOverlayOpen).toBe(true);
    });

    it("从 orchestration 再设置 orchestration 时 appViewMode 应回到 panes", () => {
      useActivityBarStore.setState({ appViewMode: "orchestration" });

      useActivityBarStore.getState().setAppViewMode("orchestration");

      expect(useActivityBarStore.getState().appViewMode).toBe("panes");
    });
  });

  describe("orchestration overlay 控制", () => {
    it("openOrchestrationOverlay 应打开覆盖层并隐藏侧栏", () => {
      useActivityBarStore.getState().openOrchestrationOverlay();

      const s = useActivityBarStore.getState();
      expect(s.activeView).toBe("orchestration");
      expect(s.sidebarVisible).toBe(false);
      expect(s.orchestrationOverlayOpen).toBe(true);
    });

    it("closeOrchestrationOverlay 应关闭覆盖层", () => {
      useActivityBarStore.setState({
        appViewMode: "orchestration",
        activeView: "orchestration",
        sidebarVisible: false,
        orchestrationOverlayOpen: true,
      });

      useActivityBarStore.getState().closeOrchestrationOverlay();

      const s = useActivityBarStore.getState();
      expect(s.orchestrationOverlayOpen).toBe(false);
      expect(s.appViewMode).toBe("panes");
    });

    it("toggleOrchestrationOverlay 应翻转覆盖层状态", () => {
      useActivityBarStore.setState({ orchestrationOverlayOpen: false });

      useActivityBarStore.getState().toggleOrchestrationOverlay();
      expect(useActivityBarStore.getState().orchestrationOverlayOpen).toBe(true);

      useActivityBarStore.getState().toggleOrchestrationOverlay();
      expect(useActivityBarStore.getState().orchestrationOverlayOpen).toBe(false);
    });
  });

  describe("模式切换 toggle*Mode", () => {
    it("toggleTodoMode 首次进入 todo，再次点击仅折叠共享侧栏", () => {
      useActivityBarStore.setState({ appViewMode: "panes", sidebarVisible: false });
      useActivityBarStore.getState().toggleTodoMode();
      expect(useActivityBarStore.getState().appViewMode).toBe("todo");
      expect(useActivityBarStore.getState().sidebarVisible).toBe(true);

      useActivityBarStore.getState().toggleTodoMode();
      expect(useActivityBarStore.getState().appViewMode).toBe("todo");
      expect(useActivityBarStore.getState().sidebarVisible).toBe(false);

      useActivityBarStore.getState().toggleTodoMode();
      expect(useActivityBarStore.getState().sidebarVisible).toBe(true);
    });

    it.each([
      // [action, 起始视图, 第一次切换后, 第二次切换后]
      ["toggleSelfChatMode", "panes", "selfchat", "panes"],
      ["toggleHomeMode", "home", "panes", "home"],
      ["toggleProvidersMode", "panes", "providers", "panes"],
    ] as const)("%s 应在目标视图与 panes 间切换", (action, start, first, second) => {
      useActivityBarStore.setState({ appViewMode: start });
      useActivityBarStore.getState()[action]();
      expect(useActivityBarStore.getState().appViewMode).toBe(first);
      useActivityBarStore.getState()[action]();
      expect(useActivityBarStore.getState().appViewMode).toBe(second);
    });

    it("openProvidersView 进入 providers 并递增请求序号以落到指定子页", () => {
      useActivityBarStore.setState({ appViewMode: "panes", providersViewRequest: { view: "profiles", seq: 3 } });
      useActivityBarStore.getState().openProvidersView("providers");
      const state = useActivityBarStore.getState();
      expect(state.appViewMode).toBe("providers");
      expect(state.providersViewRequest).toEqual({ view: "providers", seq: 4 });
    });

    it("toggleFilesMode 进入 files 模式应设置 activeView 为 files", () => {
      useActivityBarStore.setState({ appViewMode: "panes", activeView: "explorer" });

      useActivityBarStore.getState().toggleFilesMode();

      const s = useActivityBarStore.getState();
      expect(s.appViewMode).toBe("files");
      expect(s.activeView).toBe("files");
      expect(s.sidebarVisible).toBe(true);
    });

    it("toggleFilesMode 从 files 模式退回应恢复 explorer", () => {
      useActivityBarStore.setState({ appViewMode: "files", activeView: "files" });

      useActivityBarStore.getState().toggleFilesMode();

      const s = useActivityBarStore.getState();
      expect(s.appViewMode).toBe("panes");
      expect(s.activeView).toBe("explorer");
    });

    it("模式切换应关闭编排覆盖层", () => {
      useActivityBarStore.setState({ appViewMode: "panes", orchestrationOverlayOpen: true });
      useActivityBarStore.getState().toggleTodoMode();
      expect(useActivityBarStore.getState().orchestrationOverlayOpen).toBe(false);
    });
  });

  describe("持久化：启动回到工作现场", () => {
    const partialize = useActivityBarStore.persist.getOptions().partialize!;

    it.each([
      ["home", "home"],
      ["panes", "panes"],
      ["todo", "panes"],
      ["resources", "panes"],
    ] as const)("appViewMode=%s 保存为 %s", (mode, saved) => {
      const state = { ...useActivityBarStore.getState(), appViewMode: mode };
      expect(partialize(state)).toMatchObject({ appViewMode: saved });
    });
  });
});
