// 设备会话只能通过对端的创建或普通接管确认，不能交给本机的启动路径。
import { remoteProjectName } from "./devicesModel";
import { focusTab } from "@/hooks/useFocusTab";
import { collectPanels, collectTerminalLeaves } from "@/lib/paneTree";
import { eachLayoutTree } from "@/stores/paneLayoutHelpers";
import type { TerminalPaneLeaf } from "@/types";
import { asTabId } from "@/types/ids";
import { attachDeviceSession, createDeviceSession } from "@/services/deviceService";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import type { DeviceSummary } from "@/types/device";

export interface RemoteSessionMeta {
  projectPath: string;
  projectName?: string | null;
  cliTool?: string | null;
}

interface DeviceTarget {
  paneId: string;
  tabId: string;
  leaf: TerminalPaneLeaf;
}

// Rehydration moves sessionId to savedSessionId. Search the working copy and
// inactive layouts, matching the device as well as the PTY.
function findTarget(deviceId: string, sessionId: string): DeviceTarget | null {
  let target: DeviceTarget | null = null;
  eachLayoutTree(usePanesStore.getState(), (_, tree) => {
    if (target) return;
    for (const pane of collectPanels(tree)) {
      for (const tab of pane.tabs) {
        if (tab.contentType !== "terminal" || !tab.projectId?.startsWith(`device:${deviceId}:`)) continue;
        const leaf = collectTerminalLeaves(tab.terminalRootPane).find(
          (item) => (item.sessionId ?? item.savedSessionId) === sessionId,
        );
        if (leaf) {
          target = { paneId: pane.id, tabId: tab.id, leaf };
          return;
        }
      }
    }
  });
  return target;
}

const attaching = new Map<string, Promise<void>>();

function requestAttachment(deviceId: string, sessionId: string): Promise<void> {
  const key = JSON.stringify([deviceId, sessionId]);
  const pending = attaching.get(key);
  if (pending) return pending;
  const request = attachDeviceSession(deviceId, sessionId).finally(() => attaching.delete(key));
  attaching.set(key, request);
  return request;
}

function bindConfirmed(target: DeviceTarget, sessionId: string) {
  const { paneId, tabId, leaf } = target;
  const store = usePanesStore.getState();
  useTerminalStatusStore.getState().markSessionLive(sessionId);
  // A live prop sends TerminalView straight to recovery. The local daemon's
  // startup snapshot and OS-specific path checks cannot validate a remote PTY.
  if (!leaf.sessionId) store.updateTabSession(paneId, tabId, sessionId, leaf.id);
  if (leaf.disconnected) store.setTabDisconnected(paneId, tabId, false, leaf.id);
  store.clearRestoring(paneId, tabId, leaf.id);
}

export async function reconnectSavedDeviceSession(
  deviceId: string, sessionId: string, tabId: string, leafId: string,
): Promise<void> {
  await requestAttachment(deviceId, sessionId);
  const target = findTarget(deviceId, sessionId);
  if (target?.tabId === tabId && target.leaf.id === leafId) bindConfirmed(target, sessionId);
}

function openTab(device: DeviceSummary, sessionId: string, meta: RemoteSessionMeta): string | null {
  // Another click or a window restore may have inserted the tab while awaiting IPC.
  let target = findTarget(device.id, sessionId);
  if (!target) {
    usePanesStore.getState().adoptSession(sessionId, {
      projectPath: meta.projectPath,
      projectId: `device:${device.id}:${meta.projectPath}`,
      cliTool: meta.cliTool ?? undefined,
      customTitle: `${device.name} · ${remoteProjectName(meta.projectPath, meta.projectName)}`,
    });
    target = findTarget(device.id, sessionId);
  }
  if (!target) return null;
  bindConfirmed(target, sessionId);
  focusTab(asTabId(target.tabId), { focusContent: true });
  return target.tabId;
}

export async function openRemoteSession(
  device: DeviceSummary,
  sessionId: string,
  meta: RemoteSessionMeta,
): Promise<string | null> {
  const existing = findTarget(device.id, sessionId);
  if (existing?.leaf.sessionId && !existing.leaf.leaseReadOnly && !existing.leaf.disconnected
    && focusTab(asTabId(existing.tabId), { focusContent: true })) {
    return existing.tabId;
  }
  await requestAttachment(device.id, sessionId);
  return openTab(device, sessionId, meta);
}

export async function startRemoteSession(
  device: DeviceSummary,
  project: { path: string; name?: string | null },
  workspace: { name: string; path?: string | null } | null,
  cliTool: string,
): Promise<string | null> {
  const sessionId = await createDeviceSession(device.id, {
    projectPath: project.path,
    workspaceName: workspace?.name,
    workspacePath: workspace?.path ?? undefined,
    cliTool,
    cols: 120,
    rows: 32,
  });
  return openTab(device, sessionId, { projectPath: project.path, projectName: project.name, cliTool });
}
