/**
 * 新建任务弹窗选的是「工作空间」：会话在工作空间根目录起，和侧栏工作空间右键「在 Claude / Codex 中打开」
 * 是同一条启动链（`resolveWorkspaceLaunchOptions`），这里只是把它按机器摊开给弹窗用。
 */
import type { CliTool, LaunchProviderSelection, OpenTerminalOptions, SshMachine, Workspace, WorkspaceLaunchEnvironment } from "@/types";
import type { TerminalRuntimeKind } from "@/components/panes/terminalDropPaths";
import { machineOf, machineOfPath, type MachineRef } from "@/lib/workbench/machine";
import {
  getWorkspaceDefaultEnvironment,
  resolveCliEnvironmentDefault,
  resolveWorkspaceLaunchOptions,
  type AppPlatform,
} from "@/utils/workspaceLaunch";

/** 开会话用的完整启动参数（不含本次的第一句话 / 认领回调，由工作台补上）。 */
export type NewTaskLaunch = Omit<OpenTerminalOptions, "initialPrompt" | "onLaunchId">;

export interface WorkspaceOption {
  /** 工作空间 id（同一台机器上唯一） */
  id: string;
  name: string;
  label: string;
  projectCount: number;
  machine: MachineRef;
  runtimeKind: TerminalRuntimeKind;
  /** 这台机器是不是该工作空间（对当前 CLI）的默认运行位置 */
  isDefault: boolean;
  launch: NewTaskLaunch;
}

const ENVIRONMENTS: readonly WorkspaceLaunchEnvironment[] = ["local", "wsl", "ssh"];

/**
 * 每个未归档工作空间在哪些机器上能起会话：侧栏为工作空间提供本机 / WSL / SSH 三个入口，
 * 能解析出启动参数的入口就是它能去的机器（同一台机器只留一条）。
 */
export function workspaceOptions(
  workspaces: readonly Workspace[],
  cliTool: CliTool,
  machines: SshMachine[],
  platform?: AppPlatform,
): WorkspaceOption[] {
  const out: WorkspaceOption[] = [];
  for (const workspace of workspaces) {
    if (workspace.archivedAt) continue;
    const projectCount = workspace.projects.filter((project) => !project.archivedAt).length;
    const defaultEnvironment = resolveCliEnvironmentDefault(workspace, cliTool) ?? getWorkspaceDefaultEnvironment(workspace);
    const seen = new Set<string>();
    for (const environment of ENVIRONMENTS) {
      const { options, issue } = resolveWorkspaceLaunchOptions({ workspace, cliTool, machines, environment, platform });
      if (!options || issue) continue;
      const machine = machineOf(options);
      if (seen.has(machine.key)) continue;
      seen.add(machine.key);
      out.push({
        id: workspace.id,
        name: workspace.name,
        label: workspace.alias || workspace.name,
        projectCount,
        machine,
        runtimeKind: options.ssh ? "ssh" : options.wsl ? "wsl" : "local",
        isDefault: environment === defaultEnvironment,
        launch: options,
      });
    }
  }
  return out;
}

/** 有工作空间的机器（本机排第一）。 */
export function machinesOf(options: readonly WorkspaceOption[]): MachineRef[] {
  const byKey = new Map<string, MachineRef>();
  for (const option of options) if (!byKey.has(option.machine.key)) byKey.set(option.machine.key, option.machine);
  return [...byKey.values()].sort((a, b) => (a.kind === "local" ? -1 : b.kind === "local" ? 1 : a.label.localeCompare(b.label)));
}

const samePath = (a: string, b: string) => a.replace(/[\\/]+$/, "") === b.replace(/[\\/]+$/, "");

/** 路径（工作空间根或其中某个项目）属于哪个工作空间。 */
export function workspaceIdOfPath(workspaces: readonly Workspace[], path: string | undefined): string | undefined {
  if (!path) return undefined;
  const live = workspaces.filter((workspace) => !workspace.archivedAt);
  return (
    live.find((workspace) => workspace.path && samePath(workspace.path, path))
    ?? live.find((workspace) => workspace.projects.some((project) => samePath(project.path, path)))
  )?.id;
}

/**
 * 默认选哪个工作空间、哪台机器：父卡 / 右键那张卡的工作空间 → 侧栏当前展开的工作空间 → 第一个。
 * 机器优先取卡片原来跑的那台，其次是该工作空间的默认运行位置。
 */
export function preferredSelection(
  options: readonly WorkspaceOption[],
  workspaces: readonly Workspace[],
  hint: { workspaceName?: string | null; path?: string; activeWorkspaceId?: string },
): { workspaceId: string; machineKey: string } | null {
  const byName = hint.workspaceName ? workspaces.find((workspace) => workspace.name === hint.workspaceName)?.id : undefined;
  const candidates = [byName, workspaceIdOfPath(workspaces, hint.path), hint.activeWorkspaceId];
  const workspaceId = candidates.find((id) => id && options.some((option) => option.id === id)) ?? options[0]?.id;
  if (!workspaceId) return null;
  const own = options.filter((option) => option.id === workspaceId);
  const path = hint.path;
  const pathMachine = path ? machineOfPath(path) : undefined;
  const pick =
    (path ? own.find((option) => samePath(option.launch.path, path)) : undefined)
    ?? (pathMachine && pathMachine.kind !== "local" ? own.find((option) => option.machine.key === pathMachine.key) : undefined)
    ?? own.find((option) => option.isDefault)
    ?? own[0];
  return { workspaceId, machineKey: pick.machine.key };
}

/** 新建任务弹窗里选的启动环境：与启动器同一组字段（供应商模式 / 供应商 / 账号 / 启动档）。 */
export interface NewTaskEnv {
  providerSelection: LaunchProviderSelection;
  providerId?: string;
  providerAccountId?: string;
  launchProfileId?: string;
}

export const INHERIT_ENV: NewTaskEnv = { providerSelection: "inherit" };

/** 选了「指定供应商」却没选具体哪个：不能启动。 */
export function envIncomplete(env: NewTaskEnv): boolean {
  return env.providerSelection === "explicit" && !env.providerId?.trim();
}

/**
 * 把选的环境叠到工作空间解析出的启动参数上：
 * - 跟随绑定：供应商沿用工作空间 / 项目绑定（launch 里原有的）；
 * - 指定供应商：换成选的供应商和账号；
 * - 不用供应商：清掉供应商和账号；
 * 启动档选了就覆盖，空着跟随绑定。
 */
export function applyNewTaskEnv(launch: NewTaskLaunch, env: NewTaskEnv): NewTaskLaunch {
  const next: NewTaskLaunch = { ...launch, providerSelection: env.providerSelection };
  if (env.providerSelection === "explicit") {
    next.providerId = env.providerId;
    next.providerAccountId = env.providerAccountId;
  } else if (env.providerSelection === "none") {
    next.providerId = undefined;
    next.providerAccountId = undefined;
  }
  if (env.launchProfileId) next.launchProfileId = env.launchProfileId;
  return next;
}
