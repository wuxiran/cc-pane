// 官方插件 library-space（plugins/library-space）：模板与原内置资料空间一致；
// 用模拟宿主走一遍创建流程（铺模板 → 建工作空间 → 登记项目 → 开 Claude Code）和活动栏视图。
import { act, fireEvent, render, screen } from "@testing-library/react";
import * as React from "react";
import { useSyncExternalStore } from "react";
import * as ReactDOM from "react-dom";
import * as jsxRuntime from "react/jsx-runtime";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PluginHost, PluginTreeFile, PluginWorkspace } from "../../plugins/types/host";
import { activate } from "../../plugins/library-space/src/index";
import { DEFAULT_ROOT, createLibrarySpace, findLibrarySpaces } from "../../plugins/library-space/src/flow";
import { TEMPLATE_DIRS, TEMPLATE_MAP, templateFiles, templateSources } from "../../plugins/library-space/src/template";
import manifest from "../../plugins/library-space/plugin.json";

// 构建产物不进 git（npm run build:plugins 生成）；没有时 glob 为空，跳过那条用例
const BUILT = import.meta.glob<{ activate: (host: PluginHost) => unknown }>("../../src-tauri/resources/plugins/library-space/web.js");
const loadBuilt = Object.values(BUILT)[0];
type RawFiles = Record<string, string>;
const PLUGIN_TEMPLATE = import.meta.glob<string>("../../plugins/library-space/template/**/*", { query: "?raw", import: "default", eager: true });
// 原内置实现（另一条分支会删掉；不在时跳过对照）
const ORIGINAL_TEMPLATE = import.meta.glob<string>("../../cc-panes-core/assets/library-template/**/*", { query: "?raw", import: "default", eager: true });
const ORIGINAL_SERVICE = Object.values(
  import.meta.glob<string>("../../cc-panes-core/src/services/library_space_service.rs", { query: "?raw", import: "default", eager: true }),
)[0];

/** 去掉 glob 键的目录前缀：相对路径 → 内容。 */
function strip(files: RawFiles, prefix: string): RawFiles {
  return Object.fromEntries(Object.entries(files).map(([key, content]) => [key.slice(prefix.length), content]));
}
const pluginTemplate = strip(PLUGIN_TEMPLATE, "../../plugins/library-space/template/");
const originalTemplate = strip(ORIGINAL_TEMPLATE, "../../cc-panes-core/assets/library-template/");

describe("library-space template", () => {
  it("embeds every file under plugins/library-space/template and maps each one", () => {
    const onDisk = Object.keys(pluginTemplate).sort();
    expect(onDisk.length).toBeGreaterThan(0);
    expect(templateSources()).toEqual(onDisk);
    expect(TEMPLATE_MAP.map(([, source]) => source).sort()).toEqual(onDisk);
    const files = templateFiles();
    for (const file of files) {
      const source = TEMPLATE_MAP.find(([target]) => target === file.path)![1];
      expect(file.content).toBe(pluginTemplate[source]);
    }
    expect(files.filter((f) => f.executable).map((f) => f.path)).toEqual([".claude/skills/video-transcribe/scripts/transcribe.py"]);
    for (const name of ["ingest", "organize", "video-transcribe"]) {
      const skill = files.find((f) => f.path === `.claude/skills/${name}/SKILL.md`);
      expect(skill?.content.startsWith("---\nname: ")).toBe(true);
    }
  });

  it.skipIf(Object.keys(originalTemplate).length === 0)("matches the original built-in template assets byte for byte", () => {
    expect(pluginTemplate).toEqual(originalTemplate);
  });

  it.skipIf(!ORIGINAL_SERVICE)("uses the same target paths and dirs as the original Rust scaffold", () => {
    const rust = ORIGINAL_SERVICE!;
    const pairs = [...rust.matchAll(/template!\(\s*"([^"]+)",\s*"([^"]+)",?\s*\)/g)].map((m) => [m[1], m[2]]);
    expect(pairs).toEqual(TEMPLATE_MAP.map(([target, source]) => [target, source]));
    const dirs = /const DIRS: &\[&str\] = &\[([^\]]+)\]/.exec(rust)![1].match(/"([^"]+)"/g)!.map((s) => s.slice(1, -1));
    expect(dirs).toEqual([...TEMPLATE_DIRS]);
  });
});

describe("library-space manifest", () => {
  it("is an apiVersion 2 plugin with only the permissions it uses", () => {
    expect(manifest.id).toBe("library-space");
    expect(manifest.apiVersion).toBe(2);
    expect(manifest.name).toBe("素材工作区");
    expect(manifest.locales.en.name).toBe("Library Space");
    expect([...manifest.permissions].sort()).toEqual(["files", "fs", "launch", "ui", "workspaces"]);
  });
});

// ---- 模拟宿主 ----

interface MockState {
  lang: "zh" | "en";
  workspaces: PluginWorkspace[];
  picked: string[];
}

function makeHost(state: MockState) {
  const listeners = new Set<() => void>();
  const notify = vi.fn();
  const launch = vi.fn();
  const pick = vi.fn(async () => state.picked);
  const writeTree = vi.fn(async (targetDir: string, files: PluginTreeFile[]) => ({
    root: targetDir,
    written: files.map((f) => f.path),
    kept: [] as string[],
  }));
  const create = vi.fn(async (request: { name: string; path?: string; files?: PluginTreeFile[]; dirs?: string[] }) => {
    const path = request.path!.replace(/^~\//, "/home/me/");
    const workspace: PluginWorkspace = { id: `ws-${request.name}`, name: request.name, alias: null, path, projects: [] };
    state.workspaces = [...state.workspaces, workspace];
    listeners.forEach((fn) => fn());
    return { workspace, scaffold: { root: path, written: (request.files ?? []).map((f) => f.path), kept: [] as string[] } };
  });
  const addProject = vi.fn(async (workspaceId: string, path: string) => {
    const project = { id: `p-${path}`, name: path.split("/").pop()!, path };
    state.workspaces = state.workspaces.map((ws) =>
      ws.id === workspaceId || ws.name === workspaceId ? { ...ws, projects: [...ws.projects, project] } : ws,
    );
    listeners.forEach((fn) => fn());
    return project;
  });
  let cached = { workspaces: state.workspaces, currentId: null as string | null };
  const snapshot = () => {
    if (cached.workspaces !== state.workspaces) cached = { workspaces: state.workspaces, currentId: null };
    return cached;
  };
  const subscribe = (fn: () => void) => {
    listeners.add(fn);
    return () => listeners.delete(fn);
  };
  const views: Array<{ id: string; icon: string; component: React.ComponentType }> = [];

  const host = {
    id: "library-space",
    version: "1.0.0",
    apiVersion: 2,
    lang: () => state.lang,
    useLang: () => state.lang,
    t: (zh: string, en: string) => (state.lang === "zh" ? zh : en),
    notify,
    register: (_slot: string, spec: (typeof views)[number]) => {
      views.push(spec);
      return () => {};
    },
    files: { pick, url: () => "", text: async () => "" },
    fs: { writeTree },
    sessions: { launch },
    workspaces: {
      list: () => state.workspaces,
      current: () => null,
      use: () => useSyncExternalStore(subscribe, snapshot),
      subscribe: () => () => {},
      create,
      addProject,
    },
  };
  const emit = () => listeners.forEach((fn) => fn());
  return { host: host as unknown as PluginHost, emit, views, notify, launch, pick, writeTree, create, addProject };
}

describe("library-space create flow (mocked host)", () => {
  let state: MockState;
  beforeEach(() => {
    state = { lang: "zh", workspaces: [], picked: [] };
  });

  it("creates the workspace at the default path with the template and registers the project", async () => {
    const m = makeHost(state);
    const space = await createLibrarySpace(m.host, null);
    expect(m.create).toHaveBeenCalledWith({ name: "资料空间", path: DEFAULT_ROOT, files: templateFiles(), dirs: [...TEMPLATE_DIRS] });
    expect(m.writeTree).not.toHaveBeenCalled();
    expect(m.addProject).toHaveBeenCalledWith("ws-资料空间", "/home/me/CC-Panes-Library");
    expect(space).toMatchObject({ root: "/home/me/CC-Panes-Library", workspaceName: "资料空间", createdWorkspace: true });
    expect(findLibrarySpaces(state.workspaces)).toHaveLength(1);
  });

  it("uses the picked folder and the English name in English UI", async () => {
    state.lang = "en";
    const m = makeHost(state);
    const space = await createLibrarySpace(m.host, "/data/lib");
    expect(m.create).toHaveBeenCalledWith(expect.objectContaining({ name: "Library", path: "/data/lib" }));
    expect(space.root).toBe("/data/lib");
  });

  it("only fills in the template when the workspace already exists", async () => {
    state.workspaces = [{ id: "w1", name: "资料空间", alias: null, path: null, projects: [] }];
    const m = makeHost(state);
    await expect(createLibrarySpace(m.host, null)).rejects.toThrow("请先选择资料空间文件夹");
    const space = await createLibrarySpace(m.host, "/data/lib");
    expect(m.create).not.toHaveBeenCalled();
    expect(m.writeTree).toHaveBeenCalledWith("/data/lib", templateFiles(), { dirs: [...TEMPLATE_DIRS] });
    expect(m.addProject).toHaveBeenCalledWith("w1", "/data/lib");
    expect(space.createdWorkspace).toBe(false);
  });

  it("recognizes library spaces under either language's name", () => {
    const ws = (name: string, n: number): PluginWorkspace => ({
      id: name,
      name,
      alias: null,
      path: null,
      projects: Array.from({ length: n }, (_, i) => ({ id: `${i}`, name: "x", path: `/p/${name}` })),
    });
    expect(findLibrarySpaces([ws("资料空间", 1), ws("Library", 1), ws("Other", 1), ws("Library", 0)]).map((w) => w.name)).toEqual([
      "资料空间",
      "Library",
    ]);
  });
});

async function createFromDialog(activatePlugin: (host: PluginHost) => unknown) {
  const state: MockState = { lang: "zh", workspaces: [], picked: ["/data/lib"] };
  const m = makeHost(state);
  activatePlugin(m.host);
  expect(m.views.map((v) => [v.id, v.icon])).toEqual([["main", "Library"]]);
  const View = m.views[0].component;
  render(<View />);

  fireEvent.click(screen.getByRole("button", { name: "创建资料空间" }));
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "浏览" }));
  });
  expect(m.pick).toHaveBeenCalledWith(expect.objectContaining({ directory: true }));
  expect((screen.getByLabelText("资料空间文件夹") as HTMLInputElement).value).toBe("/data/lib");
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "创建并打开素材助手" }));
  });

  expect(m.create).toHaveBeenCalledWith(expect.objectContaining({ name: "资料空间", path: "/data/lib" }));
  expect(m.notify).toHaveBeenCalledWith("资料空间已创建：/data/lib", "success");
  expect(m.launch).toHaveBeenCalledWith({
    cli: "claude",
    cwd: "/data/lib",
    workspaceId: "资料空间",
    appendSystemPrompt: expect.stringContaining("素材助手"),
  });
  expect(screen.queryByRole("dialog")).toBeNull();
  // 建好后页面列出它，可直接再开
  fireEvent.click(screen.getByRole("button", { name: "打开素材助手" }));
  expect(m.launch).toHaveBeenCalledTimes(2);
}

describe("library-space view (mocked host)", () => {
  it("creates from the dialog, then launches Claude Code there", async () => {
    await createFromDialog(activate);
  });

  it.skipIf(!loadBuilt)("works from the built web.js (shared React shim)", async () => {
    (globalThis as Record<string, unknown>).__CCPANES_PLUGIN_RUNTIME__ = { React, jsxRuntime, ReactDOM };
    try {
      const mod = await loadBuilt!();
      await createFromDialog(mod.activate);
    } finally {
      delete (globalThis as Record<string, unknown>).__CCPANES_PLUGIN_RUNTIME__;
    }
  });

  it("warns when the folder already had a CLAUDE.md", async () => {
    const state: MockState = { lang: "en", workspaces: [], picked: [] };
    const m = makeHost(state);
    m.create.mockImplementationOnce(async (request) => {
      const workspace: PluginWorkspace = { id: "w", name: request.name, alias: null, path: "/home/me/CC-Panes-Library", projects: [] };
      state.workspaces = [workspace];
      m.emit();
      return { workspace, scaffold: { root: workspace.path!, written: [], kept: ["CLAUDE.md"] } };
    });
    activate(m.host);
    const View = m.views[0].component;
    render(<View />);
    fireEvent.click(screen.getByRole("button", { name: "Create Library" }));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Create and open assistant" }));
    });
    expect(m.create).toHaveBeenCalledWith(expect.objectContaining({ path: DEFAULT_ROOT }));
    expect(m.notify).toHaveBeenCalledWith(expect.stringContaining("already has a CLAUDE.md"), "warning");
    expect(m.launch).toHaveBeenCalledWith(expect.objectContaining({ cwd: "/home/me/CC-Panes-Library", workspaceId: "Library" }));
  });

  it("reports failures without launching", async () => {
    const state: MockState = { lang: "zh", workspaces: [], picked: [] };
    const m = makeHost(state);
    m.create.mockRejectedValueOnce(new Error("磁盘满了"));
    activate(m.host);
    const View = m.views[0].component;
    render(<View />);
    fireEvent.click(screen.getByRole("button", { name: "创建资料空间" }));
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "创建并打开素材助手" }));
    });
    expect(m.notify).toHaveBeenCalledWith("创建资料空间失败：磁盘满了", "error");
    expect(m.launch).not.toHaveBeenCalled();
  });
});
