import "@/i18n";
import "@/stores";
import i18n from "i18next";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { useDialogStore } from "@/stores/useDialogStore";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import WorkspaceEmptyActions, { isDistinctLaunchMethod, pickPaneContextProject, pickWorkspaceMethods } from "./WorkspaceEmptyActions";
import type { LaunchRecord } from "@/services";
import type { LaunchProfile, Panel, Tab, Workspace } from "@/types";

let seq = 0;

function record(overrides: Partial<LaunchRecord> = {}): LaunchRecord {
  seq += 1;
  return {
    id: seq,
    projectId: `proj-${seq}`,
    projectName: `proj-${seq}`,
    projectPath: `/tmp/proj-${seq}`,
    launchedAt: new Date(2026, 0, seq).toISOString(),
    ...overrides,
  };
}

vi.mock("@/services/cliToolService", () => ({ listCliTools: vi.fn().mockResolvedValue([]) }));

describe("pickWorkspaceMethods", () => {
  it("按 workspaceName 过滤并按 CLI×运行环境去重（保留最新一条）", () => {
    const records = [
      record({ workspaceName: "ws-a", cliTool: "claude", runtimeKind: "local" }),
      record({ workspaceName: "ws-a", cliTool: "claude", runtimeKind: "local" }),
      record({ workspaceName: "ws-a", cliTool: "claude", runtimeKind: "wsl" }),
      record({ workspaceName: "ws-b", cliTool: "codex", runtimeKind: "local" }),
    ];

    const methods = pickWorkspaceMethods(records, "ws-a");

    expect(methods).toHaveLength(2);
    expect(methods[0]).toBe(records[0]);
    expect(methods.map((m) => `${m.cliTool}|${m.runtimeKind}`)).toEqual([
      "claude|local",
      "claude|wsl",
    ]);
  });

  it("排除纯终端记录并遵守 max 上限", () => {
    const records = [
      record({ workspaceName: "ws-a", cliTool: "none" }),
      record({ workspaceName: "ws-a", cliTool: undefined }),
      record({ workspaceName: "ws-a", cliTool: "claude", runtimeKind: "local" }),
      record({ workspaceName: "ws-a", cliTool: "claude", runtimeKind: "wsl" }),
      record({ workspaceName: "ws-a", cliTool: "codex", runtimeKind: "local" }),
    ];

    expect(pickWorkspaceMethods(records, "ws-a")).toHaveLength(3);
    expect(pickWorkspaceMethods(records, "ws-a", 2)).toHaveLength(2);
    expect(pickWorkspaceMethods(records, "ws-missing")).toHaveLength(0);
  });
});

describe("isDistinctLaunchMethod", () => {
  it("本地且无运行配置/供应商的记录与「开始」胶囊等价，不再重复列出", () => {
    expect(isDistinctLaunchMethod(record({ cliTool: "claude" }))).toBe(false);
    expect(isDistinctLaunchMethod(record({ cliTool: "claude", runtimeKind: "local" }))).toBe(false);
  });

  it("WSL / SSH、运行配置、指定供应商或账号的记录保留", () => {
    expect(isDistinctLaunchMethod(record({ cliTool: "claude", runtimeKind: "wsl" }))).toBe(true);
    expect(isDistinctLaunchMethod(record({ cliTool: "codex", runtimeKind: "ssh" }))).toBe(true);
    expect(isDistinctLaunchMethod(record({ cliTool: "claude", launchProfileId: "p1" }))).toBe(true);
    expect(isDistinctLaunchMethod(record({ cliTool: "claude", providerId: "prov" }))).toBe(true);
    expect(isDistinctLaunchMethod(record({ cliTool: "claude", providerAccountId: "acc" }))).toBe(true);
  });
});

function workspace(paths: string[]): Workspace {
  return {
    id: "ws",
    name: "ws",
    createdAt: "2026-01-01T00:00:00Z",
    projects: paths.map((path, index) => ({ id: `p-${index}`, path })),
  };
}

function tab(overrides: Partial<Tab> = {}): Tab {
  return {
    id: `tab-${(seq += 1)}`,
    title: "Terminal",
    contentType: "terminal",
    projectId: "",
    projectPath: "",
    sessionId: null,
    ...overrides,
  };
}

function panel(tabs: Tab[]): Panel {
  return { type: "panel", id: "pane-1", tabs, activeTabId: tabs[0]?.id ?? "" };
}

describe("pickPaneContextProject", () => {
  it("命中本窗格内其它终端标签指向的项目", () => {
    const ws = workspace(["D:\\repos\\alpha", "D:\\repos\\beta"]);
    const pane = panel([
      tab({ projectPath: "" }),
      tab({ projectPath: "D:\\repos\\beta", projectId: "p-1" }),
    ]);

    expect(pickPaneContextProject(ws, pane)?.id).toBe("p-1");
  });

  it("跨路径形式等价（WSL /mnt 形式与 Windows 盘符视为同一项目）", () => {
    const ws = workspace(["D:\\repos\\alpha"]);
    const pane = panel([tab({ projectPath: "/mnt/d/repos/alpha" })]);

    expect(pickPaneContextProject(ws, pane)?.id).toBe("p-0");
  });

  it("没有窗格、没有终端标签、或项目不在该工作空间时返回 undefined", () => {
    const ws = workspace(["D:\\repos\\alpha"]);

    expect(pickPaneContextProject(ws, undefined)).toBeUndefined();
    expect(pickPaneContextProject(ws, panel([tab()]))).toBeUndefined();
    expect(
      pickPaneContextProject(ws, panel([tab({ projectPath: "D:\\repos\\other" })])),
    ).toBeUndefined();
    expect(
      pickPaneContextProject(
        ws,
        panel([tab({ contentType: "browser", projectPath: "D:\\repos\\alpha" })]),
      ),
    ).toBeUndefined();
  });
});

describe("常用方式", () => {
  it("按运行配置分开列出并带着该配置启动；已删除的配置不列", async () => {
    await i18n.changeLanguage("en");
    const setPendingLaunch = vi.fn();
    useDialogStore.setState({ setPendingLaunch });
    useLaunchProfilesStore.setState({
      profiles: [
        { id: "p1", name: "Profile One", targetTools: ["claude"] },
        { id: "p2", name: "Profile Two", targetTools: ["claude"] },
      ] as unknown as LaunchProfile[],
      loaded: true,
    });
    const base = { workspaceName: "ws", cliTool: "claude", projectPath: "/tmp/alpha" };
    render(<WorkspaceEmptyActions workspace={workspace(["/tmp/alpha"])} records={[
      record({ ...base, launchProfileId: "p1" }),
      record({ ...base, launchProfileId: "p2" }),
      record({ ...base, launchProfileId: "p1" }),
      record({ ...base, launchProfileId: "gone" }),
    ]} />);

    expect(screen.getAllByText(/^Profile (One|Two) · /)).toHaveLength(2);
    expect(screen.getAllByText("Claude Code")).toHaveLength(2);
    await userEvent.click(screen.getByText(/^Profile Two · /));
    expect(setPendingLaunch).toHaveBeenCalledWith(expect.objectContaining({ cliTool: "claude", launchProfileId: "p2" }));
  });
});
