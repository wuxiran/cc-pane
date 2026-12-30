import { apiDelete, apiGet, apiJson, invokeOrApi, isTauriRuntime } from "./apiClient";
import type {
  SshMachine,
  SshConnectivityResult,
  SshMachineUpsertRequest,
  WslDistro,
} from "@/types";

export async function listSshMachines(): Promise<SshMachine[]> {
  return invokeOrApi<SshMachine[]>("list_ssh_machines", undefined, () =>
    apiGet<SshMachine[]>("/api/ssh-machines"),
  );
}

/** 为「用本机 Claude 打开远端目录」准备本机占位目录，返回可直接启动的本机路径（docs/126）。 */
export async function prepareRemoteWorkspace(machineId: string, path: string): Promise<string> {
  return invokeOrApi<string>("remote_workspace_prepare", { machineId, path }, () =>
    Promise.reject(new Error("Remote workspaces are only available in the desktop app")),
  );
}

export async function getSshMachine(id: string): Promise<SshMachine | null> {
  return invokeOrApi<SshMachine | null>("get_ssh_machine", { id }, () =>
    apiGet<SshMachine | null>(`/api/ssh-machines/${encodeURIComponent(id)}`),
  );
}

export async function addSshMachine(
  request: SshMachineUpsertRequest,
): Promise<SshMachine> {
  return invokeOrApi<SshMachine>("add_ssh_machine", { request }, () =>
    apiJson<SshMachine>("/api/ssh-machines", "POST", request),
  );
}

export async function updateSshMachine(
  request: SshMachineUpsertRequest,
): Promise<SshMachine> {
  return invokeOrApi<SshMachine>("update_ssh_machine", { request }, () =>
    apiJson<SshMachine>("/api/ssh-machines", "PUT", request),
  );
}

export async function removeSshMachine(id: string): Promise<void> {
  return invokeOrApi<void>("remove_ssh_machine", { id }, () =>
    apiDelete(`/api/ssh-machines/${encodeURIComponent(id)}`),
  );
}

export async function checkSshConnectivity(
  id: string,
): Promise<SshConnectivityResult> {
  return invokeOrApi<SshConnectivityResult>("check_ssh_connectivity", { id }, () =>
    apiJson<SshConnectivityResult>(
      `/api/ssh-machines/${encodeURIComponent(id)}/check`,
      "POST",
    ),
  );
}

/** 发现已安装的 WSL 分发版（仅 Windows，其他平台返回空数组） */
export async function discoverWslDistros(): Promise<WslDistro[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invokeOrApi<WslDistro[]>("discover_wsl_distros", undefined, async () => []);
}
