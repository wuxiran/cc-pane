// apiVersion 2：权限门禁、活动栏视图登记、半透明请求、停用收尾。
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PluginManifest } from "@/types/plugin";

const service = vi.hoisted(() => ({
  dataGet: vi.fn(),
  dataSet: vi.fn(),
  dataDelete: vi.fn(),
  dataList: vi.fn(),
  mediaDir: vi.fn(),
  mediaImport: vi.fn(),
  mediaRemove: vi.fn(),
  mediaList: vi.fn(),
  filesPick: vi.fn(),
  fsWriteTree: vi.fn(),
  workspaceCreate: vi.fn(),
  workspaceAddProject: vi.fn(),
}));
vi.mock("@/services/pluginService", () => ({
  pluginFileUrl: (id: string, path: string) => `ccplugin://localhost/${id}/${path}`,
  pluginMediaUrl: (dir: string, name: string) => `asset://localhost/${encodeURIComponent(`${dir}/${name}`)}`,
  pluginService: service,
}));
const toasts = vi.hoisted(() => ({ toastOk: vi.fn(), toastInfo: vi.fn(), toastWarn: vi.fn(), toastErr: vi.fn() }));
vi.mock("@/lib/feedback", () => toasts);
vi.mock("./layoutSource", () => ({
  getLayoutSnapshot: () => ({ visible: true, container: { x: 0, y: 0, width: 10, height: 10 }, panes: [], edges: [] }),
  subscribeLayout: () => () => {},
  subscribeLayoutPipeEvents: vi.fn(() => () => {}),
}));

import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { createPluginHost, normalizeViewSpec, PLUGIN_RUNTIME_GLOBAL } from "./pluginHost";

const manifest = (permissions: string[]): PluginManifest => ({
  id: "demo",
  apiVersion: 2,
  name: "Demo",
  version: "1.0.0",
  description: "",
  author: "",
  permissions,
  locales: {},
  entries: { web: "web.js", styles: [] },
});

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type AnyHost = any;

function makeHost(permissions: string[]) {
  const registerView = vi.fn(() => vi.fn());
  const setBackdrop = vi.fn();
  const register = vi.fn(() => vi.fn());
  const handle = createPluginHost(manifest(permissions), { register, setSettings: vi.fn(), registerView, setBackdrop });
  return { ...handle, h: handle.host as AnyHost, registerView, setBackdrop, register };
}

describe("plugin host v2", () => {
  beforeEach(() => {
    Object.values(service).forEach((fn) => fn.mockReset());
    Object.values(toasts).forEach((fn) => fn.mockReset());
    useActivityBarStore.setState({ appViewMode: "panes" });
  });

  it("reports apiVersion 2 and publishes the shared React runtime for built plugins", () => {
    const { h } = makeHost(["ui"]);
    expect(h.apiVersion).toBe(2);
    const runtime = (globalThis as Record<string, unknown>)[PLUGIN_RUNTIME_GLOBAL] as Record<string, unknown>;
    expect(runtime.React).toBe(h.React);
    expect(typeof (runtime.jsxRuntime as { jsx: unknown }).jsx).toBe("function");
  });

  it("gates every v2 capability on its declared permission", async () => {
    const { h } = makeHost([]);
    expect(() => h.layout.get()).toThrow(/"layout"/);
    expect(() => h.layout.onPipeEvent(() => {})).toThrow(/"layout"/);
    await expect(h.data.get("a")).rejects.toThrow(/"data"/);
    await expect(h.data.set("a", 1)).rejects.toThrow(/"data"/);
    await expect(h.llm.complete({ prompt: "x" })).rejects.toThrow(/"llm"/);
    await expect(h.files.pick()).rejects.toThrow(/"files"/);
    await expect(h.media.import("/x")).rejects.toThrow(/"files"/);
    expect(() => h.media.url("a.mp4")).toThrow(/"files"/);
    expect(() => h.notify("hi")).toThrow(/"ui"/);
    expect(() => h.backdrop.set({})).toThrow(/"ui"/);
    expect(() => h.register("app.background", () => null)).toThrow(/"ui"/);
    expect(() => h.register("panes.overlay", () => null)).toThrow(/"ui"/);
    expect(() => h.register("activitybar.view", { id: "v", icon: "Film", title: { zh: "a", en: "a" }, component: () => null })).toThrow(/"ui"/);
    // v1 挂载点保持不要权限（edge-glow 等旧插件不受影响）
    expect(() => h.workspaces.list()).toThrow(/"workspaces"/);
    await expect(h.workspaces.create({ name: "x" })).rejects.toThrow(/"workspaces"/);
    expect(() => h.sessions.launch({ cli: "claude", cwd: "/x" })).toThrow(/"launch"/);
    await expect(h.fs.writeTree("/x", [])).rejects.toThrow(/"fs"/);
    expect(() => h.appearance.get()).toThrow(/"ui"/);
    expect(() => h.app.windowFocused()).toThrow(/"ui"/);
    expect(() => h.backdrop.covered()).toThrow(/"ui"/);
    expect(() => h.register("app.overlay", () => null)).not.toThrow();
    expect(service.dataGet).not.toHaveBeenCalled();
  });

  it("registers activity bar views with validation and opens / closes them", () => {
    const { h, registerView } = makeHost(["ui"]);
    const View = () => null;
    h.register("activitybar.view", { id: "studio", icon: "Clapperboard", title: { zh: "制作台", en: "Studio" }, component: View });
    expect(registerView).toHaveBeenCalledWith({ id: "studio", icon: "Clapperboard", title: { zh: "制作台", en: "Studio" }, component: View });
    expect(() => h.register("activitybar.view", { id: "Bad Id", title: { zh: "a", en: "a" }, component: View })).toThrow(/id/);
    expect(() => h.register("activitybar.view", { id: "x", title: "nope", component: View })).toThrow(/title/);
    expect(() => h.register("activitybar.view", { id: "x", title: { zh: "a", en: "b" } })).toThrow(/component/);

    h.app.openView("studio");
    expect(useActivityBarStore.getState().appViewMode).toBe("plugin:demo:studio");
    expect(h.app.viewMode()).toBe("plugin:demo:studio");
    h.app.closeView();
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");
  });

  it("defaults the view icon and clamps backdrop blur; dispose clears the backdrop", () => {
    expect(normalizeViewSpec({ id: "a", title: { zh: "a", en: "a" }, component: () => null }).icon).toBe("Puzzle");
    const { h, setBackdrop, dispose } = makeHost(["ui"]);
    h.backdrop.set({ glassBlur: 999 });
    expect(setBackdrop).toHaveBeenLastCalledWith({ glassBlur: 40, terminalOpacity: 1 });
    h.backdrop.set(null);
    expect(setBackdrop).toHaveBeenLastCalledWith(null);
    h.backdrop.set({});
    expect(setBackdrop).toHaveBeenLastCalledWith({ glassBlur: 8, terminalOpacity: 1 });
    h.backdrop.set({ terminalOpacity: 0.4 });
    expect(setBackdrop).toHaveBeenLastCalledWith({ glassBlur: 8, terminalOpacity: 0.4 });
    h.backdrop.set({ terminalOpacity: -2 });
    expect(setBackdrop).toHaveBeenLastCalledWith({ glassBlur: 8, terminalOpacity: 0 });
    h.backdrop.set({ terminalOpacity: Number.NaN });
    expect(setBackdrop).toHaveBeenLastCalledWith({ glassBlur: 8, terminalOpacity: 1 });
    dispose();
    expect(setBackdrop).toHaveBeenLastCalledWith(null);
    expect(() => h.backdrop.set({})).toThrow(/disabled/);
  });

  it("notify maps kinds onto toasts", () => {
    const { h } = makeHost(["ui"]);
    h.notify("a");
    h.notify("b", "success");
    h.notify("c", "warning");
    h.notify("d", "error");
    expect(toasts.toastInfo).toHaveBeenCalledWith("a");
    expect(toasts.toastOk).toHaveBeenCalledWith("b");
    expect(toasts.toastWarn).toHaveBeenCalledWith("c");
    expect(toasts.toastErr).toHaveBeenCalledWith("d");
  });

  it("files.pick returns paths; media urls work synchronously after prepare()", async () => {
    service.mediaDir.mockResolvedValue("/data/plugin-data/demo/media");
    service.mediaImport.mockResolvedValue({ name: "a.mp4", path: "/data/plugin-data/demo/media/a.mp4" });
    service.filesPick.mockResolvedValue(["/tmp/a.mp4", "/tmp/b.mp4"]);
    const { h, prepare } = makeHost(["files"]);
    await prepare();
    expect(await h.files.pick({ multiple: true })).toEqual(["/tmp/a.mp4", "/tmp/b.mp4"]);
    expect(service.filesPick).toHaveBeenCalledWith("demo", { title: undefined, filters: [], multiple: true, directory: false });
    expect(await h.media.import("/tmp/a.mp4")).toEqual({
      name: "a.mp4",
      url: `asset://localhost/${encodeURIComponent("/data/plugin-data/demo/media/a.mp4")}`,
    });
    expect(service.mediaImport).toHaveBeenCalledWith("demo", "/tmp/a.mp4");
    expect(h.media.url("b.png")).toContain(encodeURIComponent("/media/b.png"));
  });

  it("layout.onPipeEvent subscribes and is undone on dispose", async () => {
    const { subscribeLayoutPipeEvents } = await import("./layoutSource");
    const unsubscribe = vi.fn();
    vi.mocked(subscribeLayoutPipeEvents).mockReturnValue(unsubscribe);
    const { h, dispose } = makeHost(["layout"]);
    const fn = vi.fn();
    h.layout.onPipeEvent(fn);
    expect(subscribeLayoutPipeEvents).toHaveBeenCalledWith(fn);
    expect(h.layout.get().visible).toBe(true);
    dispose();
    expect(unsubscribe).toHaveBeenCalledOnce();
  });
});
