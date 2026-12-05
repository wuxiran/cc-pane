// 交给插件 activate(host) 的宿主接口（apiVersion 2，兼容 1）。写法参考 t3code-extensions 的 host，
// 字段说明见 docs/plugins.md，类型见 plugins/types/host.d.ts。插件和主窗口同权：
// 这里只做「用起来顺手、停用时收拾干净」，权限只控制哪几组接口能用，不是隔离。
import React, { useSyncExternalStore, type ComponentType } from "react";
import * as jsxRuntime from "react/jsx-runtime";
import * as ReactDOM from "react-dom";
import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import { pluginFileUrl, pluginService } from "@/services/pluginService";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import {
  PLUGIN_HOST_API_VERSION,
  pluginViewMode,
  type PluginLayoutSnapshot,
  type PluginManifest,
  type PluginPipeEvent,
  type PluginSessionsSnapshot,
  type PluginSlotName,
  type PluginViewSpec,
} from "@/types/plugin";
import { createDataApi, createLlmApi, createMediaApi, createNotify, type CapabilityContext } from "./hostCapabilities";
import {
  getAppearance,
  getBackdropCovered,
  getWindowFocused,
  getWindowVisible,
  subscribeAppearance,
  subscribeWindowFocus,
  useAppearanceSnapshot,
  useBackdropCoveredSnapshot,
  useWindowFocusedSnapshot,
  useWindowVisibleSnapshot,
  type PluginAppearance,
} from "./hostAppearance";
import { createFsApi, createLaunch, createWorkspacesApi } from "./hostWorkspaces";
import { getLayoutSnapshot, subscribeLayout, subscribeLayoutPipeEvents } from "./layoutSource";
import { getSessionsSnapshot, subscribeSessions } from "./sessionsSource";

/**
 * 构建出来的官方插件（plugins/ → npm run build:plugins）不打包 React：它们的
 * `react` / `react/jsx-runtime` / `react-dom` 被换成读这个全局的小垫片，和主窗口共用同一份 React。
 * 必须在 import 插件模块之前设好——本模块被运行时 store 引入时就设。
 */
export const PLUGIN_RUNTIME_GLOBAL = "__CCPANES_PLUGIN_RUNTIME__";
(globalThis as Record<string, unknown>)[PLUGIN_RUNTIME_GLOBAL] = Object.freeze({ React, jsxRuntime, ReactDOM });

export const PLUGIN_SLOTS: readonly PluginSlotName[] = ["app.overlay", "statusbar.item", "app.background", "panes.overlay"];
/** apiVersion 2 新增的挂载点，要 `ui` 权限。 */
const V2_SLOTS: readonly string[] = ["app.background", "panes.overlay", "activitybar.view"];
const VIEW_ID_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;

/** 半透明面板（让 app.background 透出来）的参数；null 表示不需要。 */
export interface PluginBackdrop {
  /** 面板磨砂模糊（px），0 = 不模糊。 */
  glassBlur: number;
  /** 终端底色浓度 0..1（同内置壁纸的「终端不透明度」）；1 = 终端不透明。 */
  terminalOpacity: number;
}

export interface PluginHostCallbacks {
  register: (slot: PluginSlotName, component: ComponentType<object>) => () => void;
  setSettings: (component: ComponentType<object> | null) => void;
  /** 活动栏全屏视图。 */
  registerView?: (spec: PluginViewSpec) => () => void;
  setBackdrop?: (backdrop: PluginBackdrop | null) => void;
}

/** 检查活动栏视图的描述，返回规整后的副本。 */
export function normalizeViewSpec(spec: unknown): PluginViewSpec {
  const value = (spec ?? {}) as Partial<PluginViewSpec>;
  if (typeof value.id !== "string" || !VIEW_ID_RE.test(value.id)) {
    throw new Error("activitybar.view: id must be lowercase letters, digits or - (max 32)");
  }
  if (typeof value.component !== "function" && typeof value.component !== "object") {
    throw new Error("activitybar.view: component is required");
  }
  const title = value.title as { zh?: unknown; en?: unknown } | undefined;
  if (!title || typeof title.zh !== "string" || typeof title.en !== "string") {
    throw new Error("activitybar.view: title must be { zh, en }");
  }
  return {
    id: value.id,
    icon: typeof value.icon === "string" ? value.icon : "Puzzle",
    title: { zh: title.zh, en: title.en },
    component: value.component as ComponentType<object>,
  };
}

export type PluginLang = "zh" | "en";

export function currentLang(): PluginLang {
  return (i18n.resolvedLanguage ?? i18n.language ?? "").toLowerCase().startsWith("zh") ? "zh" : "en";
}

const STORAGE_PREFIX = "ccplugin:";

export function pluginStorageKey(id: string, key: string): string {
  return `${STORAGE_PREFIX}${id}:${key}`;
}

/** 卸载插件时清掉它在 localStorage 里的数据。 */
export function clearPluginStorage(id: string): void {
  const prefix = `${STORAGE_PREFIX}${id}:`;
  const keys: string[] = [];
  for (let i = 0; i < localStorage.length; i += 1) {
    const key = localStorage.key(i);
    if (key?.startsWith(prefix)) keys.push(key);
  }
  keys.forEach((key) => localStorage.removeItem(key));
}

export interface PluginHostHandle {
  host: Record<string, unknown>;
  /** activate 之前调：预取媒体目录等（失败不阻止激活）。 */
  prepare: () => Promise<void>;
  /** 停用：调 onDispose、撤掉挂载、样式和订阅，之后 storage.set 等调用会抛错。 */
  dispose: () => void;
}

export function createPluginHost(manifest: PluginManifest, callbacks: PluginHostCallbacks): PluginHostHandle {
  const { id } = manifest;
  const disposers: Array<() => void> = [];
  const storageListeners = new Map<string, Set<() => void>>();
  let disposed = false;

  const alive = (what: string) => {
    if (disposed) throw new Error(`Plugin ${id} is disabled; ${what} is no longer available`);
  };
  const track = (fn: () => void) => {
    disposers.push(fn);
    return () => {
      const index = disposers.indexOf(fn);
      if (index >= 0) disposers.splice(index, 1);
      fn();
    };
  };

  const readStorage = (key: string, fallback: unknown) => {
    const raw = localStorage.getItem(pluginStorageKey(id, key));
    if (raw === null) return fallback;
    try {
      return JSON.parse(raw);
    } catch {
      return fallback;
    }
  };
  const subscribeStorage = (key: string, fn: () => void) => {
    const set = storageListeners.get(key) ?? new Set();
    set.add(fn);
    storageListeners.set(key, set);
    return () => set.delete(fn);
  };
  // useSyncExternalStore 要求快照稳定：按原始字符串缓存解析结果
  const snapshotCache = new Map<string, { raw: string | null; value: unknown }>();
  const storageSnapshot = (key: string, fallback: unknown) => {
    const raw = localStorage.getItem(pluginStorageKey(id, key));
    const cached = snapshotCache.get(key);
    if (cached && cached.raw === raw) return raw === null ? fallback : cached.value;
    const value = readStorage(key, fallback);
    snapshotCache.set(key, { raw, value });
    return value;
  };

  const requirePermission = (permission: string) => {
    if (!manifest.permissions.includes(permission)) {
      throw new Error(`Plugin ${id} must declare the "${permission}" permission in plugin.json`);
    }
  };

  const ctx: CapabilityContext = { id, requirePermission, alive, track };
  // 媒体目录：prepare() 时预取（有 files 权限才取），media.url 因此可以同步返回
  let mediaDir: string | null = null;
  let mediaDirPromise: Promise<string> | null = null;
  const loadMediaDir = () => {
    mediaDirPromise ??= pluginService.mediaDir(id).then((dir) => {
      mediaDir = dir;
      return dir;
    });
    return mediaDirPromise;
  };
  const media = createMediaApi(ctx, loadMediaDir, () => mediaDir);

  const host = {
    id,
    version: manifest.version,
    apiVersion: PLUGIN_HOST_API_VERSION,
    React,
    h: React.createElement,
    /** 给构建好的插件用的 JSX 运行时（plugins/ 的构建把 react/jsx-runtime 映射到这里）。 */
    jsxRuntime,

    register(slot: PluginSlotName | "activitybar.view", component: ComponentType<object> | PluginViewSpec) {
      alive("register");
      if (V2_SLOTS.includes(slot)) requirePermission("ui");
      if (slot === "activitybar.view") {
        if (!callbacks.registerView) throw new Error("activitybar.view is not available here");
        return track(callbacks.registerView(normalizeViewSpec(component)));
      }
      if (!PLUGIN_SLOTS.includes(slot)) throw new Error(`Unknown slot ${slot}`);
      return track(callbacks.register(slot, component as ComponentType<object>));
    },

    settings(component: ComponentType<object>) {
      alive("settings");
      callbacks.setSettings(component);
      return track(() => callbacks.setSettings(null));
    },

    storage: {
      get: (key: string, fallback?: unknown) => readStorage(key, fallback),
      set(key: string, value: unknown) {
        alive("storage.set");
        localStorage.setItem(pluginStorageKey(id, key), JSON.stringify(value));
        storageListeners.get(key)?.forEach((fn) => fn());
      },
      subscribe: (key: string, fn: () => void) => track(subscribeStorage(key, fn)),
      use(key: string, fallback?: unknown) {
        return useSyncExternalStore(
          (fn) => subscribeStorage(key, fn),
          () => storageSnapshot(key, fallback),
        );
      },
    },

    style(css: string) {
      alive("style");
      const el = document.createElement("style");
      el.dataset.ccplugin = id;
      el.textContent = css;
      document.head.appendChild(el);
      return track(() => el.remove());
    },

    files: {
      url: (path: string) => pluginFileUrl(id, path),
      async text(path: string) {
        const res = await fetch(pluginFileUrl(id, path));
        if (!res.ok) throw new Error(`Cannot read ${path}`);
        return res.text();
      },
      /** 原生文件选择框，返回绝对路径（取消时空数组）。要 `files` 权限。 */
      pick: media.pick,
    },

    sessions: {
      get(): PluginSessionsSnapshot {
        requirePermission("sessions");
        return getSessionsSnapshot();
      },
      subscribe(fn: (snapshot: PluginSessionsSnapshot) => void) {
        requirePermission("sessions");
        alive("sessions.subscribe");
        return track(subscribeSessions(() => fn(getSessionsSnapshot())));
      },
      use(): PluginSessionsSnapshot {
        requirePermission("sessions");
        return useSyncExternalStore(subscribeSessions, getSessionsSnapshot);
      },
      /** 开一个新的 CLI 标签（要 `launch`），和新标签页的启动按钮同一条路。 */
      launch: createLaunch(ctx),
    },

    workspaces: createWorkspacesApi(ctx),
    fs: createFsApi(ctx),

    appearance: {
      get(): PluginAppearance {
        requirePermission("ui");
        return getAppearance();
      },
      use(): PluginAppearance {
        requirePermission("ui");
        return useAppearanceSnapshot();
      },
      subscribe(fn: (appearance: PluginAppearance) => void) {
        requirePermission("ui");
        alive("appearance.subscribe");
        let last = getAppearance();
        return track(
          subscribeAppearance(() => {
            const next = getAppearance();
            if (next !== last) {
              last = next;
              fn(next);
            }
          }),
        );
      },
    },

    layout: {
      get(): PluginLayoutSnapshot {
        requirePermission("layout");
        return getLayoutSnapshot();
      },
      subscribe(fn: (snapshot: PluginLayoutSnapshot) => void) {
        requirePermission("layout");
        alive("layout.subscribe");
        return track(subscribeLayout(() => fn(getLayoutSnapshot())));
      },
      use(): PluginLayoutSnapshot {
        requirePermission("layout");
        return useSyncExternalStore(subscribeLayout, getLayoutSnapshot);
      },
      /** 编排管道事件（与 canvas 模式监听的 orchestration-pipe-event 同一份载荷）。 */
      onPipeEvent(fn: (event: PluginPipeEvent) => void) {
        requirePermission("layout");
        alive("layout.onPipeEvent");
        return track(subscribeLayoutPipeEvents(fn));
      },
    },

    data: createDataApi(ctx),
    llm: createLlmApi(ctx),
    media: media.media,
    notify: createNotify(ctx),

    app: {
      /** 主区当前视图（"panes" / "home" / "plugin:<id>:<view>" …）。 */
      viewMode(): string {
        requirePermission("ui");
        return useActivityBarStore.getState().appViewMode;
      },
      useViewMode(): string {
        requirePermission("ui");
        return useActivityBarStore((s) => s.appViewMode);
      },
      /** 切到本插件登记过的全屏视图。 */
      openView(viewId: string) {
        requirePermission("ui");
        alive("app.openView");
        useActivityBarStore.getState().setAppViewMode(pluginViewMode(id, viewId));
      },
      /** 回到分屏。 */
      closeView() {
        requirePermission("ui");
        const mode = useActivityBarStore.getState().appViewMode;
        if (mode.startsWith(`plugin:${id}:`)) useActivityBarStore.getState().setAppViewMode("panes");
      },
      /** 窗口有焦点且没被隐藏。 */
      windowFocused(): boolean {
        requirePermission("ui");
        return getWindowFocused();
      },
      useWindowFocused(): boolean {
        requirePermission("ui");
        return useWindowFocusedSnapshot();
      },
      /** 窗口没被隐藏（最小化 / 切到别的桌面），不管焦点。 */
      windowVisible(): boolean {
        requirePermission("ui");
        return getWindowVisible();
      },
      useWindowVisible(): boolean {
        requirePermission("ui");
        return useWindowVisibleSnapshot();
      },
      onWindowFocusChange(fn: (focused: boolean) => void) {
        requirePermission("ui");
        alive("app.onWindowFocusChange");
        return track(subscribeWindowFocus(() => fn(getWindowFocused())));
      },
    },

    backdrop: {
      /**
       * 让分屏面板变半透明，透出 app.background（同内置壁纸的处理：光斑隐藏、终端底色按
       * terminalOpacity 变淡）；传 null 恢复不透明。停用插件时自动恢复。
       */
      set(backdrop: { glassBlur?: number; terminalOpacity?: number } | null) {
        requirePermission("ui");
        alive("backdrop.set");
        const glassBlur = Math.max(0, Math.min(40, Number(backdrop?.glassBlur ?? 8) || 0));
        const rawOpacity = Number(backdrop?.terminalOpacity ?? 1);
        const terminalOpacity = Number.isFinite(rawOpacity) ? Math.max(0, Math.min(1, rawOpacity)) : 1;
        callbacks.setBackdrop?.(backdrop ? { glassBlur, terminalOpacity } : null);
      },
      /**
       * 背景是否被完全挡住：浅色主题 + 分屏里有终端时，分屏区会垫一层不透明面板色
       * （同内置壁纸暂停视频的判断）。挡住时请暂停视频省电。
       */
      covered(): boolean {
        requirePermission("ui");
        return getBackdropCovered();
      },
      useCovered(): boolean {
        requirePermission("ui");
        return useBackdropCoveredSnapshot();
      },
    },

    lang: currentLang,
    useLang(): PluginLang {
      useTranslation();
      return currentLang();
    },
    t: (zh: string, en: string) => (currentLang() === "zh" ? zh : en),

    onDispose(fn: () => void) {
      alive("onDispose");
      return track(fn);
    },
  };

  const dispose = () => {
    if (disposed) return;
    disposed = true;
    for (const fn of disposers.splice(0).reverse()) {
      try {
        fn();
      } catch (cause) {
        console.error(`[plugin ${id}] dispose failed`, cause);
      }
    }
    storageListeners.clear();
    callbacks.setBackdrop?.(null);
  };

  const prepare = async () => {
    if (!manifest.permissions.includes("files")) return;
    try {
      await loadMediaDir();
    } catch (cause) {
      mediaDirPromise = null;
      console.warn(`[plugin ${id}] media dir unavailable`, cause);
    }
  };

  return { host: Object.freeze(host), prepare, dispose };
}
