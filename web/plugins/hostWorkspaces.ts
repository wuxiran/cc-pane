// apiVersion 2：工作空间（`workspaces`）、开 CLI 标签（`launch`）、往授权目录铺文件（`fs`）。
// 写操作都走带权限核对的插件专用后端命令；开标签走和新标签页 / 空态启动按钮同一条
// useDialogStore.setPendingLaunch 通道（App 级唯一的 useOpenTerminal 消费）。
import { useSyncExternalStore } from "react";
import { pluginService, type PluginTreeFile, type PluginTreeReport } from "@/services/pluginService";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { useDialogStore } from "@/stores/useDialogStore";
import { useSshMachinesStore } from "@/stores/useSshMachinesStore";
import { useWorkspacesStore } from "@/stores/useWorkspacesStore";
import type { Workspace } from "@/types";
import { resolveWorkspaceProjectLaunchOptions } from "@/utils/workspaceLaunch";
import { toError, type CapabilityContext } from "./hostCapabilities";

export interface PluginWorkspaceProject {
  id: string;
  /** 别名，没有时取目录名。 */
  name: string;
  path: string;
}

export interface PluginWorkspace {
  id: string;
  /** 工作空间名（唯一，addProject / launch 用它定位）。 */
  name: string;
  alias: string | null;
  path: string | null;
  projects: PluginWorkspaceProject[];
}

export interface PluginWorkspacesSnapshot {
  workspaces: PluginWorkspace[];
  /** 侧栏当前展开的工作空间 id。 */
  currentId: string | null;
}

function baseName(path: string): string {
  return path.split(/[/\\]/).filter(Boolean).pop() ?? path;
}

export function toPluginWorkspace(ws: Workspace): PluginWorkspace {
  return {
    id: ws.id,
    name: ws.name,
    alias: ws.alias ?? null,
    path: ws.path ?? null,
    projects: ws.projects.map((project) => ({
      id: project.id,
      name: project.alias || baseName(project.path),
      path: project.path,
    })),
  };
}

// 快照按 store 里的数组身份缓存（useSyncExternalStore 要求稳定）
let cacheKey: { workspaces: Workspace[]; currentId: string | null } | null = null;
let cacheValue: PluginWorkspacesSnapshot = { workspaces: [], currentId: null };

export function getWorkspacesSnapshot(): PluginWorkspacesSnapshot {
  const { workspaces, expandedWorkspaceId } = useWorkspacesStore.getState();
  const currentId = expandedWorkspaceId ?? null;
  if (cacheKey && cacheKey.workspaces === workspaces && cacheKey.currentId === currentId) return cacheValue;
  cacheKey = { workspaces, currentId };
  cacheValue = { workspaces: workspaces.map(toPluginWorkspace), currentId };
  return cacheValue;
}

function subscribeWorkspaces(fn: () => void): () => void {
  return useWorkspacesStore.subscribe(fn);
}

export interface CreateWorkspaceRequest {
  name: string;
  /** 工作空间目录；可用 `~/` 开头。给了就成为本插件的 fs 授权目录。 */
  path?: string;
  /** 在登记工作空间之前铺进目录的文件（要 `fs`），已存在的不覆盖。 */
  files?: PluginTreeFile[];
  /** 要建的空目录（相对 path，要 `fs`）。 */
  dirs?: string[];
}

export function createWorkspacesApi(ctx: CapabilityContext) {
  const findByIdOrName = (idOrName: string) =>
    useWorkspacesStore.getState().workspaces.find((ws) => ws.id === idOrName || ws.name === idOrName);

  return {
    list(): PluginWorkspace[] {
      ctx.requirePermission("workspaces");
      return getWorkspacesSnapshot().workspaces;
    },
    current(): PluginWorkspace | null {
      ctx.requirePermission("workspaces");
      const snapshot = getWorkspacesSnapshot();
      return snapshot.workspaces.find((ws) => ws.id === snapshot.currentId) ?? null;
    },
    use(): PluginWorkspacesSnapshot {
      ctx.requirePermission("workspaces");
      return useSyncExternalStore(subscribeWorkspaces, getWorkspacesSnapshot);
    },
    subscribe(fn: (snapshot: PluginWorkspacesSnapshot) => void): () => void {
      ctx.requirePermission("workspaces");
      ctx.alive("workspaces.subscribe");
      let last = getWorkspacesSnapshot();
      return ctx.track(
        subscribeWorkspaces(() => {
          const next = getWorkspacesSnapshot();
          if (next !== last) {
            last = next;
            fn(next);
          }
        }),
      );
    },
    async create(request: CreateWorkspaceRequest): Promise<{ workspace: PluginWorkspace; scaffold: PluginTreeReport | null }> {
      ctx.requirePermission("workspaces");
      ctx.alive("workspaces.create");
      if ((request.files?.length || request.dirs?.length) && !request.path) {
        throw new Error("workspaces.create: files / dirs need a path");
      }
      if (request.files?.length || request.dirs?.length) ctx.requirePermission("fs");
      try {
        const result = await pluginService.workspaceCreate(ctx.id, request);
        await useWorkspacesStore.getState().load();
        return { workspace: toPluginWorkspace(result.workspace), scaffold: result.scaffold ?? null };
      } catch (cause) {
        throw toError(cause);
      }
    },
    /** 把目录登记为项目（已登记过时返回原项目）。`workspace` 可以是 id 或名字。 */
    async addProject(workspace: string, path: string): Promise<PluginWorkspaceProject> {
      ctx.requirePermission("workspaces");
      ctx.alive("workspaces.addProject");
      const ws = findByIdOrName(workspace);
      if (!ws) throw new Error(`Workspace ${workspace} not found`);
      try {
        const project = await pluginService.workspaceAddProject(ctx.id, ws.name, path);
        await useWorkspacesStore.getState().load();
        return { id: project.id, name: project.alias || baseName(project.path), path: project.path };
      } catch (cause) {
        throw toError(cause);
      }
    },
  };
}

export interface LaunchRequest {
  /** CLI id：claude / codex / gemini / opencode …，"none" 为普通 shell。 */
  cli: string;
  /** 工作目录（绝对路径）。 */
  cwd: string;
  /** 归属的工作空间（id 或名字）。cwd 是它的某个项目时，按该项目的启动配置（环境、运行配置）启动。 */
  workspaceId?: string;
  /** 首条输入（只在首次启动时注入）。 */
  prompt?: string;
  /** 追加的系统提示。 */
  appendSystemPrompt?: string;
}

const CLI_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;

function samePath(a: string, b: string): boolean {
  const norm = (p: string) => p.replace(/[\\/]+$/, "").replace(/\\/g, "/");
  return norm(a) === norm(b);
}

/** host.sessions.launch：开一个新的 CLI 标签，和新标签页 / 空态启动按钮同一条路。 */
export function createLaunch(ctx: CapabilityContext) {
  return (request: LaunchRequest): void => {
    ctx.requirePermission("launch");
    ctx.alive("sessions.launch");
    if (!request || typeof request.cwd !== "string" || !request.cwd.trim()) throw new Error("sessions.launch: cwd is required");
    if (typeof request.cli !== "string" || !CLI_RE.test(request.cli)) throw new Error(`sessions.launch: invalid cli "${request.cli}"`);
    const workspaces = useWorkspacesStore.getState().workspaces;
    const workspace = request.workspaceId
      ? workspaces.find((ws) => ws.id === request.workspaceId || ws.name === request.workspaceId)
      : undefined;
    if (request.workspaceId && !workspace) throw new Error(`Workspace ${request.workspaceId} not found`);
    const project = workspace?.projects.find((item) => samePath(item.path, request.cwd));
    const extras = {
      initialPrompt: request.prompt?.trim() ? request.prompt : undefined,
      appendSystemPrompt: request.appendSystemPrompt?.trim() ? request.appendSystemPrompt : undefined,
    };
    // 先回到分屏：新标签落在分屏布局里
    useActivityBarStore.getState().setAppViewMode("panes");
    if (workspace && project) {
      const { options } = resolveWorkspaceProjectLaunchOptions({
        workspace,
        project,
        cliTool: request.cli,
        machines: useSshMachinesStore.getState().machines,
      });
      if (options) {
        useDialogStore.getState().setPendingLaunch({
          path: options.path,
          workspaceName: options.workspaceName,
          workspacePath: options.workspacePath,
          providerId: options.providerId ?? "",
          providerSelection: options.providerSelection ?? "inherit",
          launchProfileId: options.launchProfileId,
          cliTool: options.cliTool,
          ssh: options.ssh,
          wsl: options.wsl,
          machineName: options.machineName,
          ...extras,
        });
        return;
      }
    }
    useDialogStore.getState().setPendingLaunch({
      path: request.cwd,
      workspaceName: workspace?.name,
      workspacePath: workspace?.path,
      providerId: "",
      providerSelection: "inherit",
      cliTool: request.cli,
      ...extras,
    });
  };
}

/** host.fs.writeTree：只能写进用户在本插件的选择框里选的文件夹、或本插件新建的工作空间目录（后端核对）。 */
export function createFsApi(ctx: CapabilityContext) {
  return {
    async writeTree(targetDir: string, files: PluginTreeFile[], options: { dirs?: string[] } = {}): Promise<PluginTreeReport> {
      ctx.requirePermission("fs");
      ctx.alive("fs.writeTree");
      try {
        return await pluginService.fsWriteTree(ctx.id, targetDir, files, options.dirs ?? []);
      } catch (cause) {
        throw toError(cause);
      }
    },
  };
}
