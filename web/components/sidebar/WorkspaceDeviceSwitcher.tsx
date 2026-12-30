// 工作空间分区的标题：选择侧栏显示哪台电脑（本机 / 已添加的设备）的工作空间。
import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { ChevronsUpDown, Laptop, Monitor, Server } from "lucide-react";
import { deviceStatus } from "@/components/devices/devicesModel";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { toast } from "@/components/ui/toast";
import { isTauriRuntime } from "@/services/runtime";
import { useDevicesStore } from "@/stores/useDevicesStore";
import { useExplorerSectionsStore } from "@/stores/useExplorerSectionsStore";
import type { DeviceSnapshot, DeviceSummary } from "@/types/device";
import { getErrorMessage } from "@/utils";
import { sidebarSectionTitleClass } from "./sidebarStyles";

const LOCAL = "local";

/** 当前选中的设备；null = 本机。设备列表没加载完、或选中的设备已被移除时都按本机显示。 */
export function useSelectedWorkspaceDevice(active: boolean): DeviceSummary | null {
  const desktop = isTauriRuntime();
  const load = useDevicesStore((s) => s.load);
  const selectedId = useExplorerSectionsStore((s) => s.workspaceDeviceId);
  const device = useDevicesStore((s) => s.devices.find((item) => item.id === selectedId));
  useEffect(() => {
    if (!desktop || !active || useDevicesStore.getState().loaded) return;
    void load().catch((error) => toast.error(getErrorMessage(error)));
  }, [active, desktop, load]);
  return desktop ? device ?? null : null;
}

function StatusDot({ snapshot }: { snapshot: DeviceSnapshot | undefined }) {
  if (!snapshot) return null;
  return <span aria-hidden="true" className="size-1.5 shrink-0 rounded-full"
    style={{ background: snapshot.online ? "var(--app-status-success)" : "var(--app-status-warning)" }} />;
}

function DeviceIcon({ device }: { device: DeviceSummary }) {
  const Icon = device.connection.kind === "ssh" ? Server : Monitor;
  return <Icon className="size-3.5 shrink-0" />;
}

export default function WorkspaceDeviceSwitcher({ device }: { device: DeviceSummary | null }) {
  const { t } = useTranslation("sidebar");
  const devices = useDevicesStore((s) => s.devices);
  const snapshots = useDevicesStore((s) => s.snapshots);
  const refreshAll = useDevicesStore((s) => s.refreshAll);
  const select = useExplorerSectionsStore((s) => s.selectWorkspaceDevice);

  return (
    <DropdownMenu onOpenChange={(open) => { if (open) void refreshAll(); }}>
      <DropdownMenuTrigger asChild>
        <button type="button" title={device?.targetLabel ?? t("devices.switchDevice")}
          className={`${sidebarSectionTitleClass} -ml-1 flex min-w-0 items-center gap-1.5 rounded px-1 hover:text-[var(--app-text-primary)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)] data-[state=open]:text-[var(--app-text-primary)]`}>
          {device ? <DeviceIcon device={device} /> : <Laptop className="size-3.5 shrink-0" />}
          <span className="truncate">{device?.name ?? t("devices.localWorkspaces")}</span>
          {device && <StatusDot snapshot={snapshots[device.id]} />}
          <ChevronsUpDown className="size-3 shrink-0" aria-hidden="true" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="min-w-48 max-w-72" aria-label={t("devices.switchDevice")}>
        <DropdownMenuRadioGroup value={device?.id ?? LOCAL}
          onValueChange={(value) => select(value === LOCAL ? null : value)}>
          <DropdownMenuRadioItem value={LOCAL} className="text-xs">
            <Laptop className="size-3.5 shrink-0" />{t("devices.thisComputer")}
          </DropdownMenuRadioItem>
          {devices.map((item) => (
            <DropdownMenuRadioItem key={item.id} value={item.id} title={item.targetLabel} className="text-xs">
              <DeviceIcon device={item} />
              <span className="min-w-0 flex-1 truncate">{item.name}</span>
              <StatusDot snapshot={snapshots[item.id]} />
              <span className="shrink-0 text-[10px] text-[var(--app-text-tertiary)]">
                {t(`devices.status.${deviceStatus(snapshots[item.id])}`)}
              </span>
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
