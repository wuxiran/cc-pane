// 「用本机 Claude 打开」远端目录（docs/126）：Claude 与凭证在本机，文件和命令经 SSH 落在对方电脑。
// 后端给每个远端目录准备一个本机占位目录，之后就是一次普通的本机启动——启动档、供应商、账号、
// 续接都是现成的。
import { prepareRemoteWorkspace } from "@/services/sshMachineService";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { useDialogStore } from "@/stores/useDialogStore";
import type { LaunchProfile, SshMachine } from "@/types";
import type { DeviceSummary } from "@/types/device";

/**
 * 设备对应的 SSH 主机：SSH 设备直接引用；直连设备只知道地址，按主机名匹配。同一主机名可能存了
 * 多条（端口转发到不同电脑、不同用户），这里判断不了是哪条，全部返回由用户选。
 */
export function sshMachinesForDevice(device: DeviceSummary, machines: SshMachine[]): SshMachine[] {
  const { connection } = device;
  if (connection.kind === "ssh") return machines.filter((machine) => machine.id === connection.machineId);
  let host: string;
  try {
    host = new URL(connection.baseUrl).hostname.replace(/^\[|\]$/g, "").toLowerCase();
  } catch {
    return [];
  }
  return machines.filter((machine) => machine.host.trim().toLowerCase() === host);
}

/** 几条主机名相同时，靠用户和端口区分。 */
export function sshMachineLabel(machine: SshMachine): string {
  const target = `${machine.user ? `${machine.user}@` : ""}${machine.host}:${machine.port}`;
  return machine.name && machine.name !== target ? `${machine.name} (${target})` : target;
}

export function claudeProfiles(profiles: LaunchProfile[]): LaunchProfile[] {
  return profiles.filter((profile) => profile.targetTools.length === 0 || profile.targetTools.includes("claude"));
}

/** `choose` = 打开启动器，自己挑供应商 / 账号；否则按启动档（缺省为默认档）直接启动。 */
export type LocalClaudeLaunch = { choose: true } | { choose?: false; launchProfileId?: string };

export async function openLocalClaude(machineId: string, remotePath: string, launch: LocalClaudeLaunch): Promise<void> {
  const path = await prepareRemoteWorkspace(machineId, remotePath);
  const dialogs = useDialogStore.getState();
  if (launch.choose) {
    dialogs.openLauncher({ manualPath: path, cliTool: "claude" });
    return;
  }
  const activity = useActivityBarStore.getState();
  if (activity.appViewMode !== "panes") activity.setAppViewMode("panes");
  dialogs.setPendingLaunch({
    path,
    cliTool: "claude",
    providerId: "",
    providerSelection: "inherit",
    launchProfileId: launch.launchProfileId,
  });
}
