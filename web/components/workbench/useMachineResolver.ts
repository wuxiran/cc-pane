import { useEffect } from "react";
import { useSshMachinesStore, useWorkspacesStore } from "@/stores";
import { buildMachineResolver, type MachineResolver } from "@/lib/workbench/hostFilter";

let sshMachinesRequested = false;
// 每张卡都会调这个 hook：按两份 store 快照的身份缓存一个解析器，别每张卡各建一遍。
let cached: { workspaces: unknown; machines: unknown; resolve: MachineResolver } | null = null;

/** 工作台用的「任务在哪台机器上」解析器：跟着工作空间登记和已保存的 SSH 机器变。 */
export function useMachineResolver(): MachineResolver {
  const workspaces = useWorkspacesStore((s) => s.workspaces);
  const machines = useSshMachinesStore((s) => s.machines);
  useEffect(() => {
    // SSH 机器列表平时只在设备页加载；这里没有就拉一次，好把 ssh:// 路径对回 machineId。
    if (sshMachinesRequested || useSshMachinesStore.getState().machines.length > 0) return;
    sshMachinesRequested = true;
    void useSshMachinesStore.getState().load();
  }, []);
  if (!cached || cached.workspaces !== workspaces || cached.machines !== machines) {
    cached = { workspaces, machines, resolve: buildMachineResolver(workspaces, machines) };
  }
  return cached.resolve;
}
