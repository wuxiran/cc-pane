import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PluginManifest } from "@/types/plugin";

vi.mock("@/services/pluginService", () => ({
  pluginFileUrl: (id: string, path: string) => `ccplugin://localhost/${id}/${path}`,
}));
vi.mock("./sessionsSource", () => ({
  getSessionsSnapshot: () => ({ state: "idle", counts: {}, sessions: [] }),
  subscribeSessions: () => () => {},
}));

import { clearPluginStorage, createPluginHost, pluginStorageKey } from "./pluginHost";

const manifest = (permissions: string[] = ["ui"]): PluginManifest => ({
  id: "demo",
  apiVersion: 1,
  name: "Demo",
  version: "1.0.0",
  description: "",
  author: "",
  permissions,
  locales: {},
  entries: { web: "web.js", styles: [] },
});

type Host = {
  register: (slot: string, c: unknown) => () => void;
  storage: { get: (k: string, f?: unknown) => unknown; set: (k: string, v: unknown) => void; subscribe: (k: string, fn: () => void) => () => void };
  style: (css: string) => () => void;
  sessions: { get: () => unknown };
  files: { url: (p: string) => string };
  onDispose: (fn: () => void) => () => void;
};

describe("createPluginHost", () => {
  beforeEach(() => {
    localStorage.clear();
    document.head.innerHTML = "";
  });

  it("registers into slots and undoes everything on dispose", () => {
    const unregister = vi.fn();
    const register = vi.fn(() => unregister);
    const setSettings = vi.fn();
    const { host, dispose } = createPluginHost(manifest(), { register, setSettings });
    const h = host as unknown as Host;
    const onDispose = vi.fn();

    h.register("app.overlay", () => null);
    h.style(".x{}");
    h.onDispose(onDispose);
    expect(() => h.register("nope", () => null)).toThrow(/Unknown slot/);
    expect(document.head.querySelectorAll("style[data-ccplugin=demo]")).toHaveLength(1);

    dispose();
    expect(unregister).toHaveBeenCalledOnce();
    expect(onDispose).toHaveBeenCalledOnce();
    expect(document.head.querySelectorAll("style")).toHaveLength(0);
    expect(() => h.storage.set("a", 1)).toThrow(/disabled/);
  });

  it("namespaces storage per plugin, notifies subscribers and clears on uninstall", () => {
    const { host } = createPluginHost(manifest(), { register: () => () => {}, setSettings: () => {} });
    const h = host as unknown as Host;
    const seen = vi.fn();
    h.storage.subscribe("color", seen);
    expect(h.storage.get("color", "red")).toBe("red");
    h.storage.set("color", { v: "blue" });
    expect(localStorage.getItem(pluginStorageKey("demo", "color"))).toBe('{"v":"blue"}');
    expect(h.storage.get("color")).toEqual({ v: "blue" });
    expect(seen).toHaveBeenCalledOnce();
    localStorage.setItem("ccplugin:other:color", "1");
    clearPluginStorage("demo");
    expect(localStorage.getItem(pluginStorageKey("demo", "color"))).toBeNull();
    expect(localStorage.getItem("ccplugin:other:color")).toBe("1");
  });

  it("gates session access on the declared permission", () => {
    const callbacks = { register: () => () => {}, setSettings: () => {} };
    const without = createPluginHost(manifest(["ui"]), callbacks).host as unknown as Host;
    expect(() => without.sessions.get()).toThrow(/sessions/);
    const withPerm = createPluginHost(manifest(["ui", "sessions"]), callbacks).host as unknown as Host;
    expect(withPerm.sessions.get()).toMatchObject({ state: "idle" });
    expect(withPerm.files.url("a.png")).toBe("ccplugin://localhost/demo/a.png");
  });
});
