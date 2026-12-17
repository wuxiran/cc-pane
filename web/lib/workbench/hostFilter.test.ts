import { describe, expect, it } from "vitest";
import { makeThread } from "@/test/utils/workbenchFixtures";
import type { Workspace } from "@/types";
import {
  applyFilter,
  buildMachineResolver,
  EMPTY_HIDDEN,
  facetsOf,
  hiddenCount,
  isFilterActive,
  passesFilter,
  type HiddenSets,
} from "./hostFilter";

const local = makeThread({ id: "l", project: { path: "/repo/app", workspace: "alpha" } });
const ssh = makeThread({ id: "s", project: { path: "ssh://dev@build-box:2222/srv/api", workspace: "alpha" } });
const sshOther = makeThread({ id: "s2", project: { path: "ssh://build-box/srv/web", workspace: null } });
const wslUnc = makeThread({ id: "w", project: { path: "\\\\wsl.localhost\\Ubuntu\\home\\me\\tool", workspace: "beta" } });
// 登记为 WSL 的项目：路径本身看不出来，要靠工作空间登记
const wslRegistered = makeThread({ id: "wr", project: { path: "C:\\src\\svc", workspace: "beta" } });
const all = [local, ssh, sshOther, wslUnc, wslRegistered];

const workspaces = [
  {
    wsl: { distro: "Ubuntu" },
    archivedAt: null,
    projects: [{ path: "C:\\src\\svc", wslRemotePath: "/home/me/svc" }],
  },
] as unknown as Workspace[];
const machines = [{ id: "m-1", name: "Build box", host: "build-box", port: 2222, user: "dev" }];
const resolve = buildMachineResolver(workspaces, machines);

const hide = (partial: Partial<HiddenSets>): HiddenSets => ({ ...EMPTY_HIDDEN, ...partial });

describe("hostFilter · 主机解析（和新建任务选机器同一套键）", () => {
  it("登记的项目按登记认；没登记的按路径认；已保存的 SSH 机器用 machineId 和名字", () => {
    expect(resolve(local)).toEqual({ key: "local", kind: "local", label: "" });
    expect(resolve(wslRegistered).key).toBe("wsl:Ubuntu");
    expect(resolve(wslUnc).key).toBe("wsl:Ubuntu");
    expect(resolve(ssh)).toEqual({ key: "ssh:m-1", kind: "ssh", label: "Build box" });
    expect(resolve(sshOther)).toEqual({ key: "ssh:build-box:22", kind: "ssh", label: "build-box" });
  });
});

describe("hostFilter · 取值与筛选", () => {
  it("列出三组取值和数量；本机 / 无工作空间排最前", () => {
    const facets = facetsOf(all, resolve);
    expect(facets.host.map((option) => [option.key, option.count])).toEqual([
      ["local", 1],
      ["ssh:m-1", 1],
      ["ssh:build-box:22", 1],
      ["wsl:Ubuntu", 2],
    ]);
    expect(facets.workspace.map((option) => [option.key, option.count])).toEqual([
      ["", 1],
      ["alpha", 2],
      ["beta", 2],
    ]);
    expect(facets.project.map((option) => option.label)).toEqual(["api", "app", "svc", "tool", "web"]);
  });

  it("主机、工作空间、项目三者都勾着才显示", () => {
    const hidden = hide({ host: ["ssh:m-1"], workspace: ["beta"] });
    expect(all.filter((thread) => passesFilter(thread, hidden, resolve)).map((thread) => thread.id)).toEqual(["l", "s2"]);
    expect(hiddenCount(all, hidden, resolve)).toBe(3);
  });

  it("没隐藏任何东西时原样返回（不新建数组）；新出现的取值默认显示", () => {
    expect(applyFilter(all, EMPTY_HIDDEN, resolve)).toBe(all);
    const newcomer = makeThread({ id: "n", project: { path: "ssh://new-host/x", workspace: "gamma" } });
    expect(passesFilter(newcomer, hide({ host: ["wsl:Ubuntu"] }), resolve)).toBe(true);
  });

  it("只隐藏了已经不存在的取值，不算筛选中", () => {
    const facets = facetsOf(all, resolve);
    expect(isFilterActive(hide({ host: ["ssh:gone"] }), facets)).toBe(false);
    expect(isFilterActive(hide({ project: [facets.project[0].key] }), facets)).toBe(true);
  });
});
