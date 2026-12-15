// 远程数据始终留在设备快照里，不参与本机的路径匹配、分组、拖放和归档。
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, Loader2, Monitor, RefreshCw, Server } from "lucide-react";
import { deviceStatus, joinSessions, visibleCliTools } from "@/components/devices/devicesModel";
import { RemoteProjectRow, RemoteSessionButton, useDeviceSessionActions } from "@/components/devices/RemoteWorkspaceRows";
import { toast } from "@/components/ui/toast";
import { isTauriRuntime } from "@/services/runtime";
import { useDevicesStore } from "@/stores/useDevicesStore";
import type { DeviceSnapshot, DeviceSummary } from "@/types/device";
import { getErrorMessage } from "@/utils";
import { startVisibleInterval } from "@/utils/visibleInterval";
import { sidebarSectionHeaderClass, sidebarSectionTitleClass } from "./sidebarStyles";
import WorkspaceGroupHeader from "./WorkspaceGroupHeader";

export default function RemoteWorkspaceSections({ active }: { active: boolean }) {
  const devices = useDevicesStore((s) => s.devices);
  const load = useDevicesStore((s) => s.load);
  const desktop = isTauriRuntime();
  useEffect(() => {
    if (!desktop || !active || useDevicesStore.getState().loaded) return;
    void load().catch((error) => toast.error(getErrorMessage(error)));
  }, [active, desktop, load]);

  if (!desktop) return null;
  return devices.map((device) => (
    <DeviceSection key={device.id} device={device} active={active} />
  ));
}

function DeviceSection({ device, active }: { device: DeviceSummary; active: boolean }) {
  const { t } = useTranslation("sidebar");
  const [expanded, setExpanded] = useState(false);
  const snapshot = useDevicesStore((s) => s.snapshots[device.id]);
  const refreshing = useDevicesStore((s) => s.refreshing[device.id]);
  const refresh = useDevicesStore((s) => s.refresh);
  const status = deviceStatus(snapshot);
  const Icon = device.connection.kind === "ssh" ? Server : Monitor;

  useEffect(() => {
    if (!expanded || !active) return;
    const update = () => void refresh(device.id);
    if (document.visibilityState !== "hidden") update();
    return startVisibleInterval(update, 10_000);
  }, [active, device.id, expanded, refresh]);

  return (
    <section aria-label={device.name}>
      <div className={sidebarSectionHeaderClass}>
        <button type="button" aria-expanded={expanded} title={device.targetLabel}
          onClick={() => setExpanded(!expanded)}
          className={`${sidebarSectionTitleClass} flex min-w-0 flex-1 items-center gap-1.5 hover:text-[var(--app-text-primary)]`}>
          <Icon className="size-3.5 shrink-0" />
          <span className="truncate">{device.name}</span>
          {snapshot && <span className="size-1.5 shrink-0 rounded-full" title={t(`devices.status.${status}`)}
            style={{ background: snapshot.online ? "var(--app-status-success)" : "var(--app-status-warning)" }} />}
          <ChevronDown className={`size-3 shrink-0 ${expanded ? "" : "-rotate-90"}`} />
        </button>
        {expanded && (
          <button type="button" disabled={refreshing} aria-label={t("devices.refresh")} title={t("devices.refresh")}
            onClick={() => void refresh(device.id)}
            className="rounded p-1 text-[var(--app-text-tertiary)] hover:bg-[var(--app-hover)]">
            {refreshing ? <Loader2 className="size-3 animate-spin" /> : <RefreshCw className="size-3" />}
          </button>
        )}
      </div>
      {expanded && (snapshot?.online
        ? <RemoteTree device={device} snapshot={snapshot} />
        : <p role="status" title={snapshot?.error ?? undefined} className="px-2 py-1 text-xs text-[var(--app-text-tertiary)]">{t(`devices.status.${status}`)}</p>)}
    </section>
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
