import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toastErr } from "@/lib/feedback";
import { usePanesStore, useWorkspacesStore } from "@/stores";
import { useLayoutScopeStore } from "@/stores/useLayoutScopeStore";
import { useDialogStore } from "@/stores/useDialogStore";
import { createPanel } from "@/lib/paneTree";
import { historyService, localHistoryService } from "@/services";
import { layoutScopePolicy } from "./useLayoutScopeSync";
import { useOpenTerminal } from "./useOpenTerminal";

vi.mock("@/lib/feedback", () => ({
  toastErr: vi.fn(),
}));

describe("useOpenTerminal host path guard", () => {
  beforeEach(() => {
    vi.mocked(toastErr).mockReset();
    useDialogStore.setState({ pendingLaunch: null });
    useLayoutScopeStore.getState().resetForTest();
    useWorkspacesStore.setState({
      workspaces: [],
      expandedWorkspaceId: null,
      loading: false,
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    layoutScopePolicy.isolationEnabled = false;
  });

  it("blocks a Windows local path before creating a tab on a non-Windows host", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
    const openProject = vi.fn();
    usePanesStore.setState({ openProject } as never);
    const { result } = renderHook(() => useOpenTerminal());

    act(() => result.current({ path: "D:\\repo", cliTool: "codex" }));

    expect(openProject).not.toHaveBeenCalled();
    expect(toastErr).toHaveBeenCalledWith(expect.stringContaining("D:\\repo"));
  });

  it("persists an independent launch cwd in history and restorable tab metadata", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Linux x86_64");
    const add = vi.spyOn(historyService, "add").mockResolvedValue(1);
    vi.spyOn(localHistoryService, "initProjectHistory").mockResolvedValue(undefined);
    const openProject = vi.fn();
    usePanesStore.setState({ openProject } as never);
    const { result } = renderHook(() => useOpenTerminal());
    act(() => result.current({ path: "/repo", workspacePath: "/workspace", launchCwd: "/worktree" }));
    expect(openProject).toHaveBeenCalledWith(expect.objectContaining({
      projectPath: "/repo", workspacePath: "/workspace",
      launchExtras: expect.objectContaining({ launchCwd: "/worktree" }),
    }));
    const recorded = add.mock.calls[add.mock.calls.length - 1];
    expect(recorded?.[7]).toBe("/workspace");
    expect(recorded?.[8]).toBe("/worktree");
  });

  it("onLaunchId 拿到的就是写进标签与启动记录的那个 launch id", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Linux x86_64");
    const add = vi.spyOn(historyService, "add").mockResolvedValue(1);
    vi.spyOn(localHistoryService, "initProjectHistory").mockResolvedValue(undefined);
    const openProject = vi.fn();
    usePanesStore.setState({ openProject } as never);
    const onLaunchId = vi.fn();
    const { result } = renderHook(() => useOpenTerminal());
    act(() => result.current({ path: "/repo", cliTool: "claude", onLaunchId }));
    expect(onLaunchId).toHaveBeenCalledTimes(1);
    const launchId = onLaunchId.mock.calls[0]?.[0];
    expect(launchId).toMatch(/^launch-/);
    expect(openProject).toHaveBeenCalledWith(expect.objectContaining({ launchId }));
    expect(add.mock.calls[add.mock.calls.length - 1]?.[0]).toBe(launchId);
  });

  it("onLaunchId 抛错不挡开终端", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Linux x86_64");
    vi.spyOn(historyService, "add").mockResolvedValue(1);
    vi.spyOn(localHistoryService, "initProjectHistory").mockResolvedValue(undefined);
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const openProject = vi.fn();
    usePanesStore.setState({ openProject } as never);
    const { result } = renderHook(() => useOpenTerminal());
    act(() => result.current({ path: "/repo", cliTool: "claude", onLaunchId: () => { throw new Error("boom"); } }));
    expect(openProject).toHaveBeenCalledTimes(1);
    expect(error).toHaveBeenCalled();
  });

  it("consumes a worktree launch without letting workspace ownership override its actual cwd", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
    const add = vi.spyOn(historyService, "add").mockResolvedValue(1);
    vi.spyOn(localHistoryService, "initProjectHistory").mockResolvedValue(undefined);
    const openProject = vi.fn();
    usePanesStore.setState({ openProject } as never);
    useDialogStore.getState().setPendingLaunch({
      path: "/repo-worktrees/task/packages/app", launchCwd: "/repo-worktrees/task/packages/app",
      workspacePath: "/repo", providerId: "", cliTool: "none",
    });
    renderHook(() => useOpenTerminal());
    expect(openProject).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      workspacePath: "/repo", projectPath: "/repo-worktrees/task/packages/app",
      launchExtras: expect.objectContaining({ launchCwd: "/repo-worktrees/task/packages/app" }),
    }));
    expect(add.mock.calls[0]?.[8]).toBe("/repo-worktrees/task/packages/app");
    expect(useDialogStore.getState().pendingLaunch).toBeNull();
  });

  it("新建未绑定布局后打开工作空间时留在当前布局", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Linux x86_64");
    vi.spyOn(historyService, "add").mockResolvedValue(1);
    vi.spyOn(localHistoryService, "initProjectHistory").mockResolvedValue(undefined);
    const openProject = vi.fn();
    const previousRoot = createPanel();
    const currentRoot = createPanel();
    const layouts = [
      {
        id: "layout-previous",
        name: "之前布局",
        kind: "normal" as const,
        workspaceName: "Trust",
        rootPane: previousRoot,
        activePaneId: previousRoot.id,
      },
      {
        id: "layout-new",
        name: "新布局",
        kind: "normal" as const,
        rootPane: currentRoot,
        activePaneId: currentRoot.id,
      },
    ];
    usePanesStore.setState({
      openProject,
      layouts,
      currentLayoutId: "layout-new",
      rootPane: currentRoot,
      activePaneId: currentRoot.id,
      listLayouts: () => layouts,
    } as never);
    const { result } = renderHook(() => useOpenTerminal());

    act(() => result.current({
      path: "/tmp/trust",
      workspaceName: "Trust",
      cliTool: "none",
    }));

    expect(openProject).toHaveBeenCalledWith(expect.objectContaining({
      projectPath: "/tmp/trust",
      targetLayoutId: "layout-new",
      launchId: expect.stringMatching(/^launch-/),
    }));
    const openedLaunchId = openProject.mock.calls[0]?.[0]?.launchId;
    expect(vi.mocked(historyService.add).mock.calls[0]?.[0]).toBe(openedLaunchId);
  });

  it("当前布局已绑定其他工作空间时仍路由到匹配布局", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Linux x86_64");
    vi.spyOn(historyService, "add").mockResolvedValue(1);
    vi.spyOn(localHistoryService, "initProjectHistory").mockResolvedValue(undefined);
    const openProject = vi.fn();
    const targetRoot = createPanel();
    const currentRoot = createPanel();
    const layouts = [
      {
        id: "layout-trust",
        name: "Trust 布局",
        kind: "normal" as const,
        workspaceName: "Trust",
        rootPane: targetRoot,
        activePaneId: targetRoot.id,
      },
      {
        id: "layout-other",
        name: "其他布局",
        kind: "normal" as const,
        workspaceName: "Other",
        rootPane: currentRoot,
        activePaneId: currentRoot.id,
      },
    ];
    usePanesStore.setState({
      openProject,
      layouts,
      currentLayoutId: "layout-other",
      rootPane: currentRoot,
      activePaneId: currentRoot.id,
      listLayouts: () => layouts,
    } as never);
    const { result } = renderHook(() => useOpenTerminal());

    act(() => result.current({
      path: "/tmp/trust",
      workspaceName: "Trust",
      cliTool: "none",
    }));

    expect(openProject).toHaveBeenCalledWith(expect.objectContaining({
      targetLayoutId: "layout-trust",
    }));
  });

  function workspacePlacementSetup(currentWorkspace?: string) {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Linux x86_64");
    vi.spyOn(historyService, "add").mockResolvedValue(1);
    vi.spyOn(localHistoryService, "initProjectHistory").mockResolvedValue(undefined);
    const openProject = vi.fn();
    const currentRoot = createPanel();
    const layouts: Array<Record<string, unknown>> = [
      { id: "layout-cur", name: "当前", kind: "normal", workspaceName: currentWorkspace, rootPane: currentRoot, activePaneId: currentRoot.id },
    ];
    const createLayout = vi.fn((name: string) => {
      const root = createPanel();
      layouts.push({ id: "layout-created", name, kind: "normal", rootPane: root, activePaneId: root.id });
      return "layout-created";
    });
    const bindLayoutWorkspace = vi.fn((id: string, workspaceName: string) => {
      const layout = layouts.find((item) => item.id === id);
      if (layout) layout.workspaceName = workspaceName;
    });
    usePanesStore.setState({
      openProject,
      createLayout,
      bindLayoutWorkspace,
      layouts,
      currentLayoutId: "layout-cur",
      rootPane: currentRoot,
      activePaneId: currentRoot.id,
      listLayouts: () => layouts,
    } as never);
    useWorkspacesStore.setState({
      workspaces: [{ id: "ws-h", name: "hseip-enterprise", alias: "HSE 企业版", path: "/w/h", projects: [] }] as never,
    });
    return { openProject, createLayout, bindLayoutWorkspace, layouts };
  }

  it("layoutPlacement=workspace：工作空间没有布局时新建一个、以别名命名并绑定，不落到当前布局", () => {
    const { openProject, createLayout, bindLayoutWorkspace } = workspacePlacementSetup("freight-platform");
    const { result } = renderHook(() => useOpenTerminal());
    act(() => result.current({ path: "/w/h", workspaceName: "hseip-enterprise", cliTool: "none", layoutPlacement: "workspace" }));
    expect(createLayout).toHaveBeenCalledWith("HSE 企业版");
    expect(bindLayoutWorkspace).toHaveBeenCalledWith("layout-created", "hseip-enterprise");
    expect(openProject).toHaveBeenCalledWith(expect.objectContaining({ targetLayoutId: "layout-created" }));
  });

  it("layoutPlacement=workspace：当前布局未绑定也不占用，仍给工作空间建自己的布局", () => {
    const { openProject, createLayout } = workspacePlacementSetup(undefined);
    const { result } = renderHook(() => useOpenTerminal());
    act(() => result.current({ path: "/w/h", workspaceName: "hseip-enterprise", cliTool: "none", layoutPlacement: "workspace" }));
    expect(createLayout).toHaveBeenCalledTimes(1);
    expect(openProject).toHaveBeenCalledWith(expect.objectContaining({ targetLayoutId: "layout-created" }));
  });

  it("layoutPlacement=workspace：已有绑定的布局就用它，第二次也不再新建", () => {
    const { openProject, createLayout } = workspacePlacementSetup("hseip-enterprise");
    const { result } = renderHook(() => useOpenTerminal());
    act(() => result.current({ path: "/w/h", workspaceName: "hseip-enterprise", cliTool: "none", layoutPlacement: "workspace" }));
    act(() => result.current({ path: "/w/h", workspaceName: "hseip-enterprise", cliTool: "none", layoutPlacement: "workspace" }));
    expect(createLayout).not.toHaveBeenCalled();
    expect(openProject).toHaveBeenLastCalledWith(expect.objectContaining({ targetLayoutId: "layout-cur" }));
  });

  it("默认落位不变：工作空间没有布局时留在当前布局，不新建", () => {
    const { openProject, createLayout } = workspacePlacementSetup("freight-platform");
    const { result } = renderHook(() => useOpenTerminal());
    act(() => result.current({ path: "/w/h", workspaceName: "hseip-enterprise", cliTool: "none" }));
    expect(createLayout).not.toHaveBeenCalled();
    expect(openProject).toHaveBeenCalledWith(expect.objectContaining({ targetLayoutId: "layout-cur" }));
  });

  it("缺少 machineId 的 SSH 启动不会创建终端", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Linux x86_64");
    const openProject = vi.fn();
    usePanesStore.setState({ openProject } as never);
    const { result } = renderHook(() => useOpenTerminal());

    act(() => result.current({
      path: "ssh://dev@example.com/home/dev/repo",
      cliTool: "none",
      ssh: {
        host: "example.com",
        port: 22,
        user: "dev",
        remotePath: "/home/dev/repo",
      },
    }));

    expect(openProject).not.toHaveBeenCalled();
    expect(toastErr).toHaveBeenCalledWith("SSH 机器标识不可用");
  });

  it("launches SSH without initializing or labeling any local history", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
    vi.spyOn(historyService, "add").mockResolvedValue(1);
    const initialize = vi.spyOn(localHistoryService, "initProjectHistory").mockResolvedValue(undefined);
    const label = vi.spyOn(localHistoryService, "createAutoLabel").mockResolvedValue("unused");
    const openProject = vi.fn();
    usePanesStore.setState({ openProject } as never);
    const { result } = renderHook(() => useOpenTerminal());
    act(() => result.current({
      path: "ssh://review@example.invalid/srv/app", workspacePath: "/local/workspace", cliTool: "claude",
      ssh: { host: "example.invalid", user: "review", port: 22, remotePath: "/srv/app", machineId: "machine" },
    }));
    expect(openProject).toHaveBeenCalledOnce();
    expect(initialize).not.toHaveBeenCalled();
    expect(label).not.toHaveBeenCalled();
  });

  it("从 SSH scope 启动本地终端时使用当前选中 workspace scope（隔离打开时）", () => {
    // 隔离默认关闭（0.12.12 热修）；本用例验证的是隔离本身的切换语义，显式打开。
    layoutScopePolicy.isolationEnabled = true;
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Linux x86_64");
    vi.spyOn(historyService, "add").mockResolvedValue(1);
    vi.spyOn(localHistoryService, "initProjectHistory").mockResolvedValue(undefined);
    const openProject = vi.fn();
    const rootPane = createPanel();
    const workspace = {
      id: "workspace-local",
      name: "Local",
      createdAt: "2024-01-01T00:00:00.000Z",
      projects: [],
    };
    useWorkspacesStore.setState({
      workspaces: [workspace],
      expandedWorkspaceId: workspace.id,
    });
    usePanesStore.setState({
      openProject,
      layouts: [{
        id: "layout-local",
        name: "Local",
        kind: "normal" as const,
        rootPane,
        activePaneId: rootPane.id,
      }],
      currentLayoutId: "layout-local",
      rootPane,
      activePaneId: rootPane.id,
      listLayouts: () => [],
    } as never);
    useLayoutScopeStore.getState().setActiveScope("ssh-machine:machine-1");
    const { result } = renderHook(() => useOpenTerminal());

    act(() => result.current({
      path: "/tmp/local",
      cliTool: "none",
    }));

    expect(useLayoutScopeStore.getState().activeScope).toBe("workspace:workspace-local");
    expect(openProject).toHaveBeenCalledWith(expect.objectContaining({
      projectPath: "/tmp/local",
    }));
  });
});
