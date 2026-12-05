// 活动栏视图：登记 / 渲染 / 插件消失时退回分屏；持久化的插件视图不存在时退回分屏；layout 源量 DOM。
import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/services/pluginService", () => ({
  pluginFileUrl: (id: string, path: string) => `ccplugin://localhost/${id}/${path}`,
  pluginMediaUrl: () => "",
  pluginService: { list: vi.fn() },
}));
vi.mock("@/services/runtime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/runtime")>()),
  isTauriRuntime: () => false,
}));

import { normalizePersistedAppViewMode, useActivityBarStore } from "@/stores/useActivityBarStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { PluginMainViews, PluginViewIcon, resolvePluginIcon } from "./PluginViews";
import { fallbackIfViewMissing, forgetPluginRun, usePluginRuntimeStore, type PluginViewEntry } from "./usePluginRuntimeStore";
import { getLayoutSnapshot, subscribeLayout } from "./layoutSource";

function view(pluginId: string, id: string, text: string): PluginViewEntry {
  return {
    key: `${pluginId}#${id}`,
    pluginId,
    mode: `plugin:${pluginId}:${id}`,
    spec: { id, icon: "Film", title: { zh: text, en: text }, component: () => <div>{text}</div> },
  };
}

describe("plugin activity bar views", () => {
  beforeEach(() => {
    usePluginRuntimeStore.setState({ views: [], ready: false, backdrops: {} });
    useActivityBarStore.setState({ appViewMode: "panes" });
  });

  it("toggles into a plugin view and back", () => {
    useActivityBarStore.getState().togglePluginView("plugin:demo:main");
    expect(useActivityBarStore.getState().appViewMode).toBe("plugin:demo:main");
    useActivityBarStore.getState().togglePluginView("plugin:demo:main");
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");
  });

  it("falls back to panes when the active plugin view disappears (disable / uninstall / crash)", () => {
    usePluginRuntimeStore.setState({ views: [view("demo", "main", "Demo"), view("other", "x", "X")], ready: true });
    useActivityBarStore.setState({ appViewMode: "plugin:demo:main" });
    forgetPluginRun("other");
    expect(useActivityBarStore.getState().appViewMode).toBe("plugin:demo:main");
    forgetPluginRun("demo");
    expect(usePluginRuntimeStore.getState().views).toHaveLength(0);
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");
  });

  it("a persisted plugin view that never registers falls back once the runtime is ready", async () => {
    useActivityBarStore.setState({ appViewMode: "plugin:gone:main" });
    // 运行时还没就绪：别的插件变动时不动它（它的插件可能还在加载）
    forgetPluginRun("someone-else");
    expect(useActivityBarStore.getState().appViewMode).toBe("plugin:gone:main");
    fallbackIfViewMissing([view("gone", "main", "x")]);
    expect(useActivityBarStore.getState().appViewMode).toBe("plugin:gone:main");
    await usePluginRuntimeStore.getState().refresh(); // 网页版：直接 ready
    expect(usePluginRuntimeStore.getState().ready).toBe(true);
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");
  });

  it("persists only home / panes / plugin view modes", () => {
    expect(normalizePersistedAppViewMode("home")).toBe("home");
    expect(normalizePersistedAppViewMode("plugin:drama-studio:main")).toBe("plugin:drama-studio:main");
    expect(normalizePersistedAppViewMode("plugin:../x")).toBe("panes");
    expect(normalizePersistedAppViewMode("dramaGen")).toBe("panes");
    expect(normalizePersistedAppViewMode(42)).toBe("panes");
  });

  it("renders visited views keep-alive with only the active one visible", () => {
    usePluginRuntimeStore.setState({ views: [view("demo", "a", "View A"), view("demo", "b", "View B")] });
    const { rerender } = render(
      <PluginMainViews activeMode="plugin:demo:a" isMounted={(mode) => mode === "plugin:demo:a"} background="red" />,
    );
    expect(screen.getByText("View A")).toBeTruthy();
    expect(screen.queryByText("View B")).toBeNull();
    rerender(<PluginMainViews activeMode="plugin:demo:b" isMounted={() => true} background="red" />);
    const layerA = screen.getByText("View A").closest("[data-main-view]") as HTMLElement;
    const layerB = screen.getByText("View B").closest("[data-main-view]") as HTMLElement;
    expect(layerA.style.opacity).toBe("0");
    expect(layerA.getAttribute("aria-hidden")).toBe("true");
    expect(layerB.style.opacity).toBe("1");
  });

  it("resolves icons by lucide name (Pascal or kebab) and accepts raw svg", () => {
    expect(resolvePluginIcon("Clapperboard")).toBeTruthy();
    expect(resolvePluginIcon("book-open")).toBe(resolvePluginIcon("BookOpen"));
    expect(resolvePluginIcon("NoSuchIcon")).toBeNull();
    const { container } = render(<PluginViewIcon icon='<svg data-x="1" viewBox="0 0 1 1"></svg>' />);
    expect(container.querySelector("svg[data-x]")).toBeTruthy();
    const fallback = render(<PluginViewIcon icon="NoSuchIcon" />);
    expect(fallback.container.querySelector("svg")).toBeTruthy();
  });
});

describe("layout source", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("measures pane elements of the current layout relative to the container", () => {
    const state = usePanesStore.getState();
    const panelId = (state.rootPane as { id: string }).id;
    useActivityBarStore.setState({ appViewMode: "panes" });
    document.body.innerHTML = `<div data-terminal-layout-view><div data-layout-stage-id="${state.currentLayoutId}"><div data-pane-id="${panelId}"></div></div></div>`;
    const rect = (x: number, y: number, w: number, h: number) =>
      ({ left: x, top: y, width: w, height: h, right: x + w, bottom: y + h, x, y, toJSON: () => ({}) }) as DOMRect;
    (document.querySelector("[data-terminal-layout-view]") as HTMLElement).getBoundingClientRect = () => rect(50, 40, 800, 600);
    (document.querySelector("[data-pane-id]") as HTMLElement).getBoundingClientRect = () => rect(60, 40, 300, 600);

    const first = getLayoutSnapshot();
    expect(first.visible).toBe(true);
    expect(first.container).toEqual({ x: 50, y: 40, width: 800, height: 600 });
    expect(first.panes).toHaveLength(1);
    expect(first.panes[0]).toMatchObject({ paneId: panelId, rect: { x: 10, y: 0, width: 300, height: 600 } });
    // 没变时返回同一个对象（useSyncExternalStore 需要）
    expect(getLayoutSnapshot()).toBe(first);

    const seen = vi.fn();
    const stop = subscribeLayout(seen);
    act(() => useActivityBarStore.setState({ appViewMode: "home" }));
    return new Promise<void>((resolve) => {
      requestAnimationFrame(() => {
        expect(getLayoutSnapshot().visible).toBe(false);
        expect(seen).toHaveBeenCalled();
        stop();
        resolve();
      });
    });
  });
});
