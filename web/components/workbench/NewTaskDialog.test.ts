import { describe, expect, it } from "vitest";
import type { Workspace } from "@/types";
import { resolveWorkspaceLaunchOptions } from "@/utils/workspaceLaunch";
import { promptWithAttachments } from "./NewTaskDialog";
import { machinesOf, preferredSelection, workspaceOptions } from "./newTaskWorkspaces";

describe("promptWithAttachments", () => {
  it("附件路径跟在第一句话后面；只有附件也算填了第一句话", () => {
    expect(promptWithAttachments(" 看这张图 ", ["/tmp/a b.png"], "local")).toBe("看这张图\n'/tmp/a b.png'");
    expect(promptWithAttachments("", ["/tmp/a.txt"], "local")).toBe("'/tmp/a.txt'");
    expect(promptWithAttachments("  ", [], "local")).toBeNull();
  });

  it("WSL 项目转成 guest 路径，SSH 项目不发本机路径", () => {
    expect(promptWithAttachments("x", ["D:\\a\\b.png"], "wsl")).toBe("x\n'/mnt/d/a/b.png'");
    expect(promptWithAttachments("x", ["/tmp/a.png"], "ssh")).toBe("x");
  });
});

describe("workspaceOptions / preferredSelection", () => {
  const ssh = { host: "h", port: 22, user: "u", remotePath: "/srv", machineId: "m1" };
  const workspaces = [
    { id: "a", name: "A", path: "/ws/a", projects: [{ id: "p", path: "/ws/a/x" }, { id: "q", path: "/ws/a/y", archivedAt: "t" }] },
    { id: "b", name: "B", path: "", projects: [{ id: "r", path: "ssh://u@h/srv", ssh }] },
    { id: "c", name: "C", path: "/ws/c", archivedAt: "t", projects: [] },
  ] as unknown as Workspace[];

  it("与侧栏工作空间启动同一份参数：本机在工作空间根目录，纯 SSH 工作空间只在那台机器上", () => {
    const options = workspaceOptions(workspaces, "claude", [], "macos");
    expect(options.map((option) => [option.id, option.machine.key, option.launch.path])).toEqual([
      ["a", "local", "/ws/a"],
      ["b", "ssh:m1", "ssh://u@h/srv"],
    ]);
    expect(options[0].projectCount).toBe(1);
    expect(options[0].launch).toEqual(
      resolveWorkspaceLaunchOptions({ workspace: workspaces[0], cliTool: "claude", machines: [], environment: "local", platform: "macos" }).options,
    );
    expect(machinesOf(options).map((machine) => machine.key)).toEqual(["local", "ssh:m1"]);
  });

  it("默认：卡片的工作空间 → 路径所在的工作空间 → 当前工作空间 → 第一个", () => {
    const options = workspaceOptions(workspaces, "claude", [], "macos");
    expect(preferredSelection(options, workspaces, { workspaceName: "B" })).toEqual({ workspaceId: "b", machineKey: "ssh:m1" });
    expect(preferredSelection(options, workspaces, { path: "/ws/a/x" })).toEqual({ workspaceId: "a", machineKey: "local" });
    expect(preferredSelection(options, workspaces, { activeWorkspaceId: "b" })?.workspaceId).toBe("b");
    expect(preferredSelection(options, workspaces, { activeWorkspaceId: "c" })?.workspaceId).toBe("a");
    expect(preferredSelection([], workspaces, {})).toBeNull();
  });
});
