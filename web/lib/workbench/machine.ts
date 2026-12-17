/**
 * 任务跑在哪台机器上：本机、WSL 发行版、SSH 机器。键与启动链的 runtimeKind 一一对应
 * （local / wsl / ssh），工作台里按机器筛选、新建任务选机器都用这一套。
 */
import type { SshConnectionInfo, Workspace, WorkspaceProject, WslLaunchInfo } from "@/types";
import { parseWslUnc } from "@/utils/wslPath";

export type MachineKind = "local" | "wsl" | "ssh";

export interface MachineRef {
  /** 稳定键：`local`、`wsl:<发行版|default>`、`ssh:<machineId|user@host:port>` */
  key: string;
  kind: MachineKind;
  /** 显示名；本机返回空串，由界面用 i18n 文案 */
  label: string;
}

export const LOCAL_MACHINE: MachineRef = { key: "local", kind: "local", label: "" };

export function machineOf(launch: { ssh?: SshConnectionInfo | null; wsl?: WslLaunchInfo | null }): MachineRef {
  const { ssh, wsl } = launch;
  if (ssh) {
    const address = `${ssh.user ? `${ssh.user}@` : ""}${ssh.host}${ssh.port && ssh.port !== 22 ? `:${ssh.port}` : ""}`;
    const id = ssh.machineId?.trim() || `${ssh.user ? `${ssh.user}@` : ""}${ssh.host}:${ssh.port || 22}`;
    return { key: `ssh:${id}`, kind: "ssh", label: address };
  }
  if (wsl) {
    const distro = wsl.distro?.trim() || "";
    return { key: `wsl:${distro || "default"}`, kind: "wsl", label: distro ? `WSL · ${distro}` : "WSL" };
  }
  return LOCAL_MACHINE;
}

/** 工作空间里登记的项目在哪台机器上跑（新建任务选机器、工作台按机器筛选共用）。 */
export function projectLaunch(
  workspace: Pick<Workspace, "wsl">,
  project: Pick<WorkspaceProject, "ssh" | "wslRemotePath">,
): { ssh?: SshConnectionInfo; wsl?: WslLaunchInfo } {
  const wsl = project.wslRemotePath ? { remotePath: project.wslRemotePath, distro: workspace.wsl?.distro } : undefined;
  return { ssh: project.ssh, wsl };
}

/**
 * 没登记在任何工作空间里的路径：从路径本身认机器（`ssh://[user@]host[:port]/…`、`\\wsl.localhost\<发行版>\…`）。
 * `machineIdOf` 用已保存的 SSH 机器把连接对回 machineId，键才和启动链一致。
 */
export function machineOfPath(
  path: string,
  machineIdOf?: (host: string, port: number, user?: string) => string | undefined,
): MachineRef {
  if (path.slice(0, 6).toLowerCase() === "ssh://") {
    const rest = path.slice(6);
    const slash = rest.indexOf("/");
    const authority = slash >= 0 ? rest.slice(0, slash) : rest;
    const at = authority.lastIndexOf("@");
    const user = at >= 0 ? authority.slice(0, at) : undefined;
    const hostPort = at >= 0 ? authority.slice(at + 1) : authority;
    const colon = hostPort.lastIndexOf(":");
    const parsedPort = colon >= 0 ? Number(hostPort.slice(colon + 1)) : NaN;
    const port = Number.isInteger(parsedPort) && parsedPort > 0 ? parsedPort : 22;
    const host = colon >= 0 && Number.isInteger(parsedPort) ? hostPort.slice(0, colon) : hostPort;
    if (host) {
      const remotePath = slash >= 0 ? rest.slice(slash) : "/";
      return machineOf({ ssh: { host, port, user: user || undefined, remotePath, machineId: machineIdOf?.(host, port, user || undefined) } });
    }
  }
  const unc = parseWslUnc(path);
  if (unc) return machineOf({ wsl: { remotePath: unc.posix, distro: unc.distro } });
  return LOCAL_MACHINE;
}
