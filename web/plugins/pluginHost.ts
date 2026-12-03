// 交给插件 activate(host) 的宿主接口（apiVersion 1）。写法参考 t3code-extensions 的 host，
// 字段说明见 docs/plugins.md。插件和主窗口同权：这里只做「用起来顺手、停用时收拾干净」，不是隔离。
import React, { useSyncExternalStore, type ComponentType } from "react";
import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import { pluginFileUrl } from "@/services/pluginService";
import type { PluginManifest, PluginSessionsSnapshot, PluginSlotName } from "@/types/plugin";
import { getSessionsSnapshot, subscribeSessions } from "./sessionsSource";

export const PLUGIN_SLOTS: readonly PluginSlotName[] = ["app.overlay", "statusbar.item"];

export interface PluginHostCallbacks {
  register: (slot: PluginSlotName, component: ComponentType<object>) => () => void;
  setSettings: (component: ComponentType<object> | null) => void;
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

  const host = {
    id,
    version: manifest.version,
    apiVersion: 1,
    React,
    h: React.createElement,

    register(slot: PluginSlotName, component: ComponentType<object>) {
      alive("register");
      if (!PLUGIN_SLOTS.includes(slot)) throw new Error(`Unknown slot ${slot}`);
      return track(callbacks.register(slot, component));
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
  };

  return { host: Object.freeze(host), dispose };
}
