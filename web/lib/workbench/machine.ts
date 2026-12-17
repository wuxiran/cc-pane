/**
 * 任务跑在哪台机器上：本机、WSL 发行版、SSH 机器。键与启动链的 runtimeKind 一一对应
 * （local / wsl / ssh），工作台里按机器筛选、新建任务选机器都用这一套。
 */
import type { SshConnectionInfo, WslLaunchInfo } from "@/types";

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
