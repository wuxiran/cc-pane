// 远程数据始终留在设备快照里，不参与本机的路径匹配、分组、拖放和归档。
import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, Loader2, RefreshCw } from "lucide-react";
import { LocalClaudeDirectoryForm } from "@/components/devices/LocalClaudeDirectoryForm";
import { deviceStatus, joinSessions, visibleCliTools } from "@/components/devices/devicesModel";
import { RemoteProjectRow, RemoteSessionButton, useDeviceSessionActions } from "@/components/devices/RemoteWorkspaceRows";
import { useDevicesStore } from "@/stores/useDevicesStore";
import { useExplorerSectionsStore } from "@/stores/useExplorerSectionsStore";
import { useSshMachinesStore } from "@/stores/useSshMachinesStore";
import type { DeviceSnapshot, DeviceSummary } from "@/types/device";
import { startVisibleInterval } from "@/utils/visibleInterval";
import { sidebarSectionHeaderClass } from "./sidebarStyles";
import WorkspaceDeviceSwitcher from "./WorkspaceDeviceSwitcher";
import WorkspaceGroupHeader from "./WorkspaceGroupHeader";

/** 选中某台设备时，替代本机工作空间树显示在侧栏里。 */
export default function RemoteWorkspaceSection({ device, active }: { device: DeviceSummary; active: boolean }) {
  const { t } = useTranslation("sidebar");
  const collapsed = useExplorerSectionsStore((s) => s.workspacesCollapsed);
  const toggleCollapsed = useExplorerSectionsStore((s) => s.toggleWorkspacesCollapsed);
  const snapshot = useDevicesStore((s) => s.snapshots[device.id]);
  const refreshing = useDevicesStore((s) => s.refreshing[device.id]);
  const refresh = useDevicesStore((s) => s.refresh);
  const status = deviceStatus(snapshot);

  // 主机清单平时由「设备」页加载；直接进侧栏时可能还没有
  useEffect(() => {
    const store = useSshMachinesStore.getState();
    if (!store.machines.length) void store.load();
  }, []);

  useEffect(() => {
    if (collapsed || !active) return;
    const update = () => void refresh(device.id);
    if (document.visibilityState !== "hidden") update();
    return startVisibleInterval(update, 10_000);
  }, [active, collapsed, device.id, refresh]);

  return (
    <section aria-label={device.name}>
      <div className={sidebarSectionHeaderClass}>
        <WorkspaceDeviceSwitcher device={device} />
        <div className="flex shrink-0 items-center gap-0.5">
          <button type="button" disabled={refreshing} aria-label={t("devices.refresh")} title={t("devices.refresh")}
            onClick={() => void refresh(device.id)}
            className="flex size-5 items-center justify-center rounded text-[var(--app-text-tertiary)] hover:text-[var(--app-text-primary)]">
            {refreshing ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}
          </button>
          <button type="button" aria-label={t("workspaces")} aria-expanded={!collapsed} onClick={toggleCollapsed}
            className="-mr-4 flex size-5 items-center justify-center rounded text-[var(--app-text-tertiary)] hover:text-[var(--app-text-primary)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]">
            <ChevronDown className={`size-3.5 transition-transform ${collapsed ? "-rotate-90" : ""}`} strokeWidth={2} aria-hidden="true" />
          </button>
        </div>
      </div>
      {!collapsed && (snapshot?.online
        ? <RemoteTree device={device} snapshot={snapshot} />
        : <OfflineDevice device={device}><p role="status" title={snapshot?.error ?? undefined} className="px-2 py-1 text-xs text-[var(--app-text-tertiary)]">{t(`devices.status.${status}`)}</p></OfflineDevice>)}
    </section>
  );
}

function OfflineDevice({ device, children }: { device: DeviceSummary; children: ReactNode }) {
  const actions = useDeviceSessionActions(device);
  return (
    <>
      {children}
      {actions.machines.length > 0 && (
        <LocalClaudeDirectoryForm key={actions.machines.map((machine) => machine.id).join()} machines={actions.machines} actions={actions} />
      )}
    </>
  );
}

function RemoteTree({ device, snapshot }: { device: DeviceSummary; snapshot: DeviceSnapshot }) {
  const { t } = useTranslation("sidebar");
  const [openId, setOpenId] = useState<string | null>(null);
  const actions = useDeviceSessionActions(device);
  const tools = visibleCliTools(snapshot.environment?.cliTools).filter((tool) => tool.installed);
  const sessions = joinSessions(snapshot.sessions, snapshot.launches);
  // 对端 /api/workspaces 返回全量注册表，与本机侧栏一致地隐藏归档项和系统空目录。
  const workspaces = snapshot.workspaces
    ?.filter((ws) => !ws.archivedAt && !ws.isDefault)
    .map((ws) => ({ ...ws, projects: ws.projects.filter((project) => !project.archivedAt) }))
    .filter((ws) => !ws.isAgentChat || ws.projects.length > 0);
  if (!workspaces?.length) {
    return <p className="px-2 py-1 text-xs text-[var(--app-text-tertiary)]">
      {workspaces ? t("devices.noWorkspaces") : t("devices.workspacesUnavailable")}
    </p>;
  }
  return workspaces.map((ws) => {
    const open = openId === ws.id;
    const running = open ? sessions.filter((session) => session.workspaceName === ws.name) : [];
    return (
      <div key={ws.id}>
        <WorkspaceGroupHeader group={ws.alias || ws.name} collapsed={!open} count={ws.projects.length}
          onToggle={() => setOpenId(open ? null : ws.id)} />
        {open && (
          <div className="ml-3 border-l border-[var(--app-border)] pl-1 text-xs">
            {ws.projects.map((project) => (
              <RemoteProjectRow key={project.id} workspace={ws} project={project} tools={tools} actions={actions} />
            ))}
            {!ws.projects.length && !running.length && (
              <p className="px-2 py-1 text-[var(--app-text-tertiary)]">{t("explorer.noProjects")}</p>
            )}
            {running.map((session) => (
              <RemoteSessionButton key={session.sessionId} session={session} fallbackPath={ws.path ?? "~"} actions={actions} />
            ))}
          </div>
        )}
      </div>
    );
  });
}
