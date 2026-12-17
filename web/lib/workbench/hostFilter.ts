/**
 * 工作台的「主机 / 工作空间 / 项目」筛选。纯函数，不碰 React。
 *
 * 主机用 `machine.ts` 的同一套键（`local` / `wsl:<发行版>` / `ssh:<machineId>`），和新建任务选机器一致：
 * 先按工作空间里登记的项目认（`projectLaunch` → `machineOf`），没登记的再从路径本身认（`machineOfPath`）。
 *
 * 筛选状态存的是「隐藏了哪些」，所以之后新出现的主机 / 工作空间 / 项目默认是勾上的。
 */
import type { SshMachine, Workspace } from "@/types";
import type { TaskThread } from "@/types/workbench";
import { projectIdentityKey } from "@/utils/projectIdentity";
import { machineOf, machineOfPath, projectLaunch, type MachineKind, type MachineRef } from "./machine";
import { projectName } from "./threads";

/** 一个任务在哪台机器上。 */
export type MachineResolver = (thread: TaskThread) => MachineRef;

/**
 * 按已登记的工作空间项目 + 已保存的 SSH 机器建一个解析器。SSH 机器有名字时显示名字（键不变）。
 */
export function buildMachineResolver(
  workspaces: readonly Pick<Workspace, "wsl" | "projects" | "archivedAt">[],
  sshMachines: readonly Pick<SshMachine, "id" | "name" | "host" | "port" | "user">[],
): MachineResolver {
  const byProject = new Map<string, MachineRef>();
  for (const workspace of workspaces) {
    for (const project of workspace.projects) {
      const key = projectIdentityKey(project.path);
      // 活跃的登记优先于归档的
      if (byProject.has(key) && (workspace.archivedAt || project.archivedAt)) continue;
      byProject.set(key, machineOf(projectLaunch(workspace, project)));
    }
  }
  const machineIdOf = (host: string, port: number, user?: string) => {
    const h = host.toLowerCase().trim();
    const u = user?.toLowerCase().trim() || undefined;
    return sshMachines.find(
      (machine) => machine.host.toLowerCase().trim() === h && machine.port === port && (machine.user?.toLowerCase().trim() || undefined) === u,
    )?.id;
  };
  const names = new Map(sshMachines.map((machine) => [`ssh:${machine.id}`, machine.name]));
  const cache = new Map<string, MachineRef>();
  return (thread) => {
    const path = thread.project.path;
    const cached = cache.get(path);
    if (cached) return cached;
    const base = byProject.get(projectIdentityKey(path)) ?? machineOfPath(path, machineIdOf);
    const name = base.kind === "ssh" ? names.get(base.key)?.trim() : undefined;
    const ref = name ? { ...base, label: name } : base;
    cache.set(path, ref);
    return ref;
  };
}

export type FilterGroup = "host" | "workspace" | "project";
export const FILTER_GROUPS: readonly FilterGroup[] = ["host", "workspace", "project"];

/** 没有工作空间的任务归到这个键下（界面显示「无工作空间」）。 */
export const NO_WORKSPACE_KEY = "";

export function workspaceKeyOf(thread: TaskThread): string {
  return thread.project.workspace ?? NO_WORKSPACE_KEY;
}

export function projectKeyOf(thread: TaskThread): string {
  return projectIdentityKey(thread.project.path);
}

export function filterKeyOf(thread: TaskThread, group: FilterGroup, resolve: MachineResolver): string {
  if (group === "host") return resolve(thread).key;
  if (group === "workspace") return workspaceKeyOf(thread);
  return projectKeyOf(thread);
}

export interface FacetOption {
  key: string;
  /** 显示名；本机 / 无工作空间为空串，由界面本地化 */
  label: string;
  /** 补充说明（项目的完整路径），做 tooltip */
  detail: string;
  kind?: MachineKind;
  count: number;
}

export type Facets = Record<FilterGroup, FacetOption[]>;

/** 当前任务里出现过的取值和数量。本机 / 无工作空间排第一，其余按显示名排。 */
export function facetsOf(threads: readonly TaskThread[], resolve: MachineResolver): Facets {
  const maps: Record<FilterGroup, Map<string, FacetOption>> = {
    host: new Map(),
    workspace: new Map(),
    project: new Map(),
  };
  const bump = (group: FilterGroup, option: Omit<FacetOption, "count">) => {
    const existing = maps[group].get(option.key);
    if (existing) existing.count += 1;
    else maps[group].set(option.key, { ...option, count: 1 });
  };
  for (const thread of threads) {
    const machine = resolve(thread);
    bump("host", { key: machine.key, label: machine.label, detail: "", kind: machine.kind });
    const workspace = workspaceKeyOf(thread);
    bump("workspace", { key: workspace, label: workspace, detail: "" });
    bump("project", {
      key: projectKeyOf(thread),
      label: projectName(thread.project.path),
      detail: thread.project.path,
      kind: machine.kind,
    });
  }
  const order = (a: FacetOption, b: FacetOption) => {
    if (!a.label !== !b.label) return a.label ? 1 : -1;
    return a.label.localeCompare(b.label) || a.key.localeCompare(b.key);
  };
  return {
    host: [...maps.host.values()].sort(order),
    workspace: [...maps.workspace.values()].sort(order),
    project: [...maps.project.values()].sort(order),
  };
}

export type HiddenSets = Record<FilterGroup, readonly string[]>;

export const EMPTY_HIDDEN: HiddenSets = { host: [], workspace: [], project: [] };

function isAnyHidden(hidden: HiddenSets): boolean {
  return FILTER_GROUPS.some((group) => hidden[group].length > 0);
}

/** 主机、工作空间、项目三者都勾着才显示。 */
export function passesFilter(thread: TaskThread, hidden: HiddenSets, resolve: MachineResolver): boolean {
  return FILTER_GROUPS.every((group) => !hidden[group].includes(filterKeyOf(thread, group, resolve)));
}

export function applyFilter<T extends TaskThread>(threads: readonly T[], hidden: HiddenSets, resolve: MachineResolver): T[] {
  if (!isAnyHidden(hidden)) return threads as T[];
  return threads.filter((thread) => passesFilter(thread, hidden, resolve));
}

/** 筛选是否真的在起作用：隐藏的取值里至少有一个是当前任务里出现的。 */
export function isFilterActive(hidden: HiddenSets, facets: Facets): boolean {
  return FILTER_GROUPS.some((group) => facets[group].some((option) => hidden[group].includes(option.key)));
}

/** 被筛掉的任务数。 */
export function hiddenCount(threads: readonly TaskThread[], hidden: HiddenSets, resolve: MachineResolver): number {
  if (!isAnyHidden(hidden)) return 0;
  return threads.reduce((sum, thread) => sum + (passesFilter(thread, hidden, resolve) ? 0 : 1), 0);
}
