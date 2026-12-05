// 当前工作空间：内置版按工作空间隔离短剧项目。
// 取侧栏当前展开的那个；都没展开时退回第一个（与内置版 workspaces[0] 一致）。
import type { PluginHost, PluginWorkspace, PluginWorkspacesSnapshot } from "../../types/host";

export function pickWorkspace(snapshot: PluginWorkspacesSnapshot): PluginWorkspace | null {
  return snapshot.workspaces.find((ws) => ws.id === snapshot.currentId) ?? snapshot.workspaces[0] ?? null;
}

/** React hook。 */
export function useCurrentWorkspace(host: PluginHost): PluginWorkspace | null {
  return pickWorkspace(host.workspaces.use());
}
