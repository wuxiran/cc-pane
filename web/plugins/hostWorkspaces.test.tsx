// workspaces / sessions.launch / fs.writeTree / appearance / backdrop.useCovered。
import { act, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PaneNode, Workspace } from "@/types";
import type { PluginManifest } from "@/types/plugin";

const service = vi.hoisted(() => ({
  filesPick: vi.fn(),
  fsWriteTree: vi.fn(),
  workspaceCreate: vi.fn(),
  workspaceAddProject: vi.fn(),
  mediaDir: vi.fn(),
}));
vi.mock("@/services/pluginService", () => ({ pluginService: service, pluginFileUrl: () => "", pluginMediaUrl: () => "" }));

import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { useDialogStore } from "@/stores/useDialogStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { useThemeStore } from "@/stores/useThemeStore";
import { useWorkspacesStore } from "@/stores/useWorkspacesStore";
import { createPluginHost } from "./pluginHost";
import { usePluginRuntimeStore } from "./usePluginRuntimeStore";

const manifest = (permissions: string[]): PluginManifest => ({
  id: "lib",
  apiVersion: 2,
  name: "Lib",
  version: "1.0.0",
  description: "",
  author: "",
  permissions,
  locales: {},
  entries: { web: "web.js", styles: [] },
});

// eslint-disable-next-line @typescript-eslint/no-explicit-any
function host(permissions: string[]): any {
  return createPluginHost(manifest(permissions), { register: () => () => {}, setSettings: () => {} }).host;
}

const ws = (id: string, name: string, projects: Array<{ id: string; path: string; alias?: string }>, path?: string): Workspace =>
  ({ id, name, createdAt: "", projects, path }) as unknown as Workspace;

describe("host.workspaces", () => {
  beforeEach(() => {
    Object.values(service).forEach((fn) => fn.mockReset());
    useWorkspacesStore.setState({
      workspaces: [ws("w1", "资料空间", [{ id: "p1", path: "/Users/me/CC-Panes-Library" }], "/Users/me/CC-Panes-Library"), ws("w2", "code", [{ id: "p2", path: "/src/app", alias: "App" }])],
      expandedWorkspaceId: "w2",
      load: vi.fn(async () => {}),
    });
  });

  it("lists workspaces with projects, reports the current one and keeps the snapshot stable", () => {
    const h = host(["workspaces"]);
    const list = h.workspaces.list();
    expect(list).toEqual([
      { id: "w1", name: "资料空间", alias: null, path: "/Users/me/CC-Panes-Library", projects: [{ id: "p1", name: "CC-Panes-Library", path: "/Users/me/CC-Panes-Library" }] },
      { id: "w2", name: "code", alias: null, path: null, projects: [{ id: "p2", name: "App", path: "/src/app" }] },
    ]);
    expect(h.workspaces.current().id).toBe("w2");
    expect(h.workspaces.list()).toBe(list);
  });

  it("use() re-renders when workspaces change", () => {
    const h = host(["workspaces"]);
    function Names() {
      const { workspaces } = h.workspaces.use();
      return <span data-testid="names">{workspaces.map((w: { name: string }) => w.name).join(",")}</span>;
    }
    render(<Names />);
    expect(screen.getByTestId("names").textContent).toBe("资料空间,code");
    act(() => useWorkspacesStore.setState({ workspaces: [ws("w3", "new", [])] }));
    expect(screen.getByTestId("names").textContent).toBe("new");
  });

  it("create passes the scaffold to the backend and needs fs for files", async () => {
    service.workspaceCreate.mockResolvedValue({ workspace: ws("w9", "lib", [], "/Users/me/L"), scaffold: { root: "/Users/me/L", written: ["CLAUDE.md"], kept: [] } });
    const files = [{ path: "CLAUDE.md", content: "x" }];
    await expect(host(["workspaces"]).workspaces.create({ name: "lib", path: "~/L", files })).rejects.toThrow(/"fs"/);
    await expect(host(["workspaces", "fs"]).workspaces.create({ name: "lib", files })).rejects.toThrow(/path/);
    const result = await host(["workspaces", "fs"]).workspaces.create({ name: "lib", path: "~/L", files, dirs: ["inbox"] });
    expect(service.workspaceCreate).toHaveBeenCalledWith("lib", { name: "lib", path: "~/L", files, dirs: ["inbox"] });
    expect(result.workspace.id).toBe("w9");
    expect(result.scaffold.written).toEqual(["CLAUDE.md"]);
    expect(useWorkspacesStore.getState().load).toHaveBeenCalled();
  });

  it("addProject resolves the workspace by id or name and surfaces backend errors", async () => {
    service.workspaceAddProject.mockResolvedValue({ id: "p9", path: "/Users/me/L" });
    const h = host(["workspaces"]);
    expect(await h.workspaces.addProject("w1", "/Users/me/L")).toEqual({ id: "p9", name: "L", path: "/Users/me/L" });
    expect(service.workspaceAddProject).toHaveBeenCalledWith("lib", "资料空间", "/Users/me/L");
    await expect(h.workspaces.addProject("nope", "/x")).rejects.toThrow(/not found/);
    service.workspaceAddProject.mockRejectedValue({ code: "X", message: "插件 lib 没有启用" });
    await expect(h.workspaces.addProject("code", "/x")).rejects.toThrow("插件 lib 没有启用");
  });
});

describe("host.sessions.launch", () => {
  beforeEach(() => {
    useDialogStore.setState({ pendingLaunch: null });
    useActivityBarStore.setState({ appViewMode: "plugin:lib:main" });
    useWorkspacesStore.setState({
      workspaces: [ws("w1", "资料空间", [{ id: "p1", path: "/lib" }], "/lib")],
    });
  });

  it("launches a workspace project through the same resolution as the new-tab page", () => {
    host(["launch"]).sessions.launch({ cli: "claude", cwd: "/lib/", workspaceId: "w1", appendSystemPrompt: "you are the assistant", prompt: "hi" });
    expect(useActivityBarStore.getState().appViewMode).toBe("panes");
    expect(useDialogStore.getState().pendingLaunch).toMatchObject({
      path: "/lib",
      workspaceName: "资料空间",
      workspacePath: "/lib",
      cliTool: "claude",
      providerId: "",
      providerSelection: "inherit",
      appendSystemPrompt: "you are the assistant",
      initialPrompt: "hi",
    });
  });

  it("launches a plain directory and validates input", () => {
    const h = host(["launch"]);
    h.sessions.launch({ cli: "codex", cwd: "/tmp/x" });
    expect(useDialogStore.getState().pendingLaunch).toMatchObject({ path: "/tmp/x", cliTool: "codex", workspaceName: undefined });
    expect(() => h.sessions.launch({ cli: "rm -rf", cwd: "/x" })).toThrow(/invalid cli/);
    expect(() => h.sessions.launch({ cli: "claude", cwd: "" })).toThrow(/cwd/);
    expect(() => h.sessions.launch({ cli: "claude", cwd: "/x", workspaceId: "missing" })).toThrow(/not found/);
  });
});

describe("host.fs.writeTree", () => {
  it("forwards to the backend, which enforces the granted folders", async () => {
    service.fsWriteTree.mockResolvedValue({ root: "/picked", written: ["a.md"], kept: [] });
    const h = host(["fs"]);
    const files = [{ path: "a.md", content: "a", executable: false }];
    expect(await h.fs.writeTree("/picked", files, { dirs: ["inbox"] })).toEqual({ root: "/picked", written: ["a.md"], kept: [] });
    expect(service.fsWriteTree).toHaveBeenCalledWith("lib", "/picked", files, ["inbox"]);
    service.fsWriteTree.mockRejectedValue("插件 lib 只能写入用户选择的文件夹或它新建的工作空间目录：/etc");
    await expect(h.fs.writeTree("/etc", files)).rejects.toThrow(/只能写入/);
  });
});

describe("host.appearance / window focus / backdrop.covered", () => {
  const terminalLayout = {
    type: "panel",
    id: "p1",
    activeTabId: "t1",
    tabs: [{ id: "t1", title: "T", contentType: "terminal", sessionId: null }],
  } as unknown as PaneNode;

  beforeEach(() => {
    useThemeStore.setState({ isDark: true, themeId: "deep-ink" });
    usePluginRuntimeStore.setState({ backdrops: {} });
    usePanesStore.setState({ rootPane: terminalLayout });
  });

  it("exposes theme, motion and animation intensity and updates use() subscribers", () => {
    const h = host(["ui"]);
    expect(h.appearance.get()).toEqual({ isDark: true, reducedMotion: false, animationIntensity: "full", themeId: "deep-ink" });
    expect(h.appearance.get()).toBe(h.appearance.get());
    function Probe() {
      const a = h.appearance.use();
      return <span data-testid="a">{`${a.isDark}/${a.animationIntensity}`}</span>;
    }
    render(<Probe />);
    expect(screen.getByTestId("a").textContent).toBe("true/full");
    const seen = vi.fn();
    h.appearance.subscribe(seen);
    act(() => useThemeStore.setState({ isDark: false, themeId: "amber-gold" }));
    expect(seen).toHaveBeenLastCalledWith(expect.objectContaining({ isDark: false, themeId: "amber-gold" }));
  });

  it("derives animation intensity from the system reduced-motion preference", () => {
    const listeners = new Set<() => void>();
    const query = {
      matches: false,
      media: "(prefers-reduced-motion: reduce)",
      addEventListener: (_: string, fn: () => void) => listeners.add(fn),
      removeEventListener: (_: string, fn: () => void) => listeners.delete(fn),
    };
    const original = window.matchMedia;
    window.matchMedia = vi.fn(() => query as unknown as MediaQueryList);
    try {
      const h = host(["ui"]);
      function Probe() {
        const a = h.appearance.use();
        return <span data-testid="m">{`${a.reducedMotion}/${a.animationIntensity}`}</span>;
      }
      render(<Probe />);
      expect(screen.getByTestId("m").textContent).toBe("false/full");
      query.matches = true;
      act(() => listeners.forEach((fn) => fn()));
      expect(screen.getByTestId("m").textContent).toBe("true/reduced");
    } finally {
      window.matchMedia = original;
    }
  });

  it("tracks window visibility regardless of focus", () => {
    const h = host(["ui"]);
    const spy = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    expect(h.app.windowVisible()).toBe(false);
    function Probe() {
      return <span data-testid="v">{String(h.app.useWindowVisible())}</span>;
    }
    render(<Probe />);
    expect(screen.getByTestId("v").textContent).toBe("false");
    spy.mockReturnValue("visible");
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(screen.getByTestId("v").textContent).toBe("true");
    spy.mockRestore();
  });

  it("tracks window focus", () => {
    const h = host(["ui"]);
    const spy = vi.spyOn(document, "hasFocus").mockReturnValue(false);
    expect(h.app.windowFocused()).toBe(false);
    const seen = vi.fn();
    h.app.onWindowFocusChange(seen);
    spy.mockReturnValue(true);
    window.dispatchEvent(new Event("focus"));
    expect(seen).toHaveBeenLastCalledWith(true);
    spy.mockRestore();
  });

  it("reports covered only for an active backdrop in a light theme over a terminal layout", () => {
    const h = host(["ui"]);
    expect(h.backdrop.covered()).toBe(false); // 没有 backdrop
    usePluginRuntimeStore.setState({ backdrops: { lib: { glassBlur: 8, terminalOpacity: 1 } } });
    expect(h.backdrop.covered()).toBe(false); // 深色
    useThemeStore.setState({ isDark: false });
    expect(h.backdrop.covered()).toBe(true);
    usePanesStore.setState({ rootPane: { ...terminalLayout, tabs: [{ id: "b", title: "B", contentType: "browser" }] } as unknown as PaneNode });
    expect(h.backdrop.covered()).toBe(false);
  });
});
