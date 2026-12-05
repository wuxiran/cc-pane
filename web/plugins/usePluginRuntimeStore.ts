// 插件运行时：拉插件列表，把启用且清单有效的插件当 ES 模块加载、调 activate(host)，
// 停用 / 卸载 / 出错时收拾干净。挂载点和设置面板也登记在这里，由 PluginSlot / 插件页读取。
import type { ComponentType } from "react";
import { create } from "zustand";
import { pluginFileUrl, pluginService } from "@/services/pluginService";
import { isTauriRuntime, logErrorSafe, logInfoSafe } from "@/services/runtime";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { pluginViewMode, type PluginInfo, type PluginManifest, type PluginSlotName, type PluginViewSpec } from "@/types/plugin";
import { createPluginHost, type PluginBackdrop, type PluginHostHandle } from "./pluginHost";

export interface SlotEntry {
  key: string;
  pluginId: string;
  Component: ComponentType<object>;
}

/** 活动栏全屏视图。`mode` 是它在 appViewMode 里的名字（plugin:<pluginId>:<viewId>）。 */
export interface PluginViewEntry {
  key: string;
  pluginId: string;
  mode: string;
  spec: PluginViewSpec;
}

const EMPTY_SLOTS = (): Record<PluginSlotName, SlotEntry[]> => ({
  "app.overlay": [],
  "statusbar.item": [],
  "app.background": [],
  "panes.overlay": [],
});

/** 当前主区停在某插件的视图上、而这个视图已经没了：退回分屏。 */
export function fallbackIfViewMissing(views: readonly PluginViewEntry[]): void {
  const { appViewMode, setAppViewMode } = useActivityBarStore.getState();
  if (!appViewMode.startsWith("plugin:")) return;
  if (!views.some((view) => view.mode === appViewMode)) setAppViewMode("panes");
}

export type PluginRunState = { status: "loading" } | { status: "active" } | { status: "error"; error: string };

interface PluginRuntimeState {
  plugins: PluginInfo[];
  listError: string | null;
  run: Record<string, PluginRunState>;
  slots: Record<PluginSlotName, SlotEntry[]>;
  views: PluginViewEntry[];
  /** 插件要求面板半透明（透出 app.background）。 */
  backdrops: Record<string, PluginBackdrop>;
  settings: Record<string, ComponentType<object>>;
  /** 首次 refresh（含所有插件激活）完成；之后才判断「持久化的插件视图还在不在」。 */
  ready: boolean;
  /** 重新拉列表，并按启用状态加载 / 停用插件。 */
  refresh: () => Promise<void>;
  /** 插件组件渲染出错：记下错误并停用它（只停这一次运行，不改开关）。 */
  reportCrash: (pluginId: string, error: unknown) => void;
}

interface Active {
  version: string;
  handle: PluginHostHandle;
  links: HTMLLinkElement[];
}

const active = new Map<string, Active>();
let loadSeq = 0;
let keySeq = 0;

function message(cause: unknown): string {
  if (cause instanceof Error) return cause.message;
  return typeof cause === "string" ? cause : JSON.stringify(cause);
}

export const usePluginRuntimeStore = create<PluginRuntimeState>((set, get) => {
  const setRun = (id: string, state: PluginRunState | null) =>
    set((s) => {
      const run = { ...s.run };
      if (state) run[id] = state;
      else delete run[id];
      return { run };
    });

  const removeSlotsOf = (id: string) => {
    set((s) => withoutPlugin(s, id));
    if (get().ready) fallbackIfViewMissing(get().views);
  };

  const deactivate = (id: string) => {
    const current = active.get(id);
    if (!current) return;
    active.delete(id);
    current.handle.dispose();
    current.links.forEach((link) => link.remove());
    removeSlotsOf(id);
  };

  const activate = async (manifest: PluginManifest) => {
    const { id } = manifest;
    setRun(id, { status: "loading" });
    const handle = createPluginHost(manifest, {
      register: (slot, Component) => {
        const entry: SlotEntry = { key: `${id}#${(keySeq += 1)}`, pluginId: id, Component };
        set((s) => ({ slots: { ...s.slots, [slot]: [...s.slots[slot], entry] } }));
        return () => set((s) => ({ slots: { ...s.slots, [slot]: s.slots[slot].filter((e) => e !== entry) } }));
      },
      setSettings: (Component) =>
        set((s) => {
          const settings = { ...s.settings };
          if (Component) settings[id] = Component;
          else delete settings[id];
          return { settings };
        }),
      registerView: (spec) => {
        const mode = pluginViewMode(id, spec.id);
        const entry: PluginViewEntry = { key: `${id}#${(keySeq += 1)}`, pluginId: id, mode, spec };
        set((s) => ({ views: [...s.views.filter((v) => v.mode !== mode), entry] }));
        return () => {
          set((s) => ({ views: s.views.filter((v) => v !== entry) }));
          if (get().ready) fallbackIfViewMissing(get().views);
        };
      },
      setBackdrop: (backdrop) =>
        set((s) => {
          const backdrops = { ...s.backdrops };
          if (backdrop) backdrops[id] = backdrop;
          else delete backdrops[id];
          return { backdrops };
        }),
    });
    const links = manifest.entries.styles.map((path) => {
      const link = document.createElement("link");
      link.rel = "stylesheet";
      link.dataset.ccplugin = id;
      link.href = pluginFileUrl(id, path);
      document.head.appendChild(link);
      return link;
    });
    active.set(id, { version: manifest.version, handle, links });
    try {
      await handle.prepare();
      // 每次启用带不同查询串：同一会话里升级、重新启用都拿到新代码
      const url = `${pluginFileUrl(id, manifest.entries.web)}?v=${encodeURIComponent(manifest.version)}-${(loadSeq += 1)}`;
      const mod = (await import(/* @vite-ignore */ url)) as { activate?: (host: unknown) => unknown };
      if (active.get(id)?.handle !== handle) return; // 加载途中被停用了
      if (typeof mod.activate !== "function") throw new Error("The entry module does not export activate(host)");
      const cleanup = await mod.activate(handle.host);
      if (active.get(id)?.handle !== handle) {
        if (typeof cleanup === "function") cleanup();
        return;
      }
      if (typeof cleanup === "function") (handle.host.onDispose as (fn: () => void) => void)(cleanup as () => void);
      setRun(id, { status: "active" });
      void logInfoSafe(`[plugin] ${id}@${manifest.version} activated`);
    } catch (cause) {
      console.error(`[plugin ${id}] activate failed`, cause);
      void logErrorSafe(`[plugin] ${id}@${manifest.version} activate failed: ${message(cause)}`);
      if (active.get(id)?.handle === handle) deactivate(id);
      setRun(id, { status: "error", error: message(cause) });
    }
  };

  return {
    plugins: [],
    listError: null,
    run: {},
    slots: EMPTY_SLOTS(),
    views: [],
    backdrops: {},
    settings: {},
    ready: false,

    refresh: async () => {
      const markReady = () => {
        if (get().ready) return;
        set({ ready: true });
        fallbackIfViewMissing(get().views);
      };
      if (!isTauriRuntime()) {
        markReady();
        return;
      }
      let plugins: PluginInfo[];
      try {
        plugins = await pluginService.list();
      } catch (cause) {
        set({ listError: message(cause) });
        markReady();
        return;
      }
      set({ plugins, listError: null });
      const wanted = new Map<string, PluginManifest>();
      for (const plugin of plugins) {
        if (plugin.source === "installed" && plugin.enabled && !plugin.error && plugin.manifest) {
          wanted.set(plugin.id, plugin.manifest);
        }
      }
      for (const id of [...active.keys()]) {
        const want = wanted.get(id);
        if (!want || want.version !== active.get(id)?.version) {
          deactivate(id);
          setRun(id, null);
        }
      }
      for (const id of Object.keys(get().run)) {
        if (!wanted.has(id)) setRun(id, null);
      }
      await Promise.all(
        [...wanted.values()]
          .filter((manifest) => !active.has(manifest.id) && get().run[manifest.id]?.status !== "error")
          .map(activate),
      );
      markReady();
    },

    reportCrash: (pluginId, error) => {
      console.error(`[plugin ${pluginId}] render failed`, error);
      void logErrorSafe(`[plugin] ${pluginId} render failed: ${message(error)}`);
      deactivate(pluginId);
      setRun(pluginId, { status: "error", error: message(error) });
    },
  };
});

/** 重新加载一个插件（开关、升级后用）：先清掉错误状态，下一次 refresh 会重新 activate。 */
export function forgetPluginRun(id: string): void {
  const current = active.get(id);
  if (current) {
    active.delete(id);
    current.handle.dispose();
    current.links.forEach((link) => link.remove());
  }
  usePluginRuntimeStore.setState((s) => {
    const run = { ...s.run };
    delete run[id];
    return { run, ...withoutPlugin(s, id) };
  });
  const state = usePluginRuntimeStore.getState();
  if (state.ready) fallbackIfViewMissing(state.views);
}

/** 去掉某插件登记的挂载、视图、设置面板和半透明请求。 */
function withoutPlugin(s: PluginRuntimeState, id: string) {
  const slots = { ...s.slots };
  for (const name of Object.keys(slots) as PluginSlotName[]) slots[name] = slots[name].filter((e) => e.pluginId !== id);
  const settings = { ...s.settings };
  delete settings[id];
  const backdrops = { ...s.backdrops };
  delete backdrops[id];
  return { slots, settings, backdrops, views: s.views.filter((v) => v.pluginId !== id) };
}
