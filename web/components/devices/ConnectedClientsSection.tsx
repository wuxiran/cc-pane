// 侧栏「设备」视图的「已连接的手机 / 平板」：凭设备令牌连进本机的客户端（iPhone / iPad 上的
// CC-Panes 等）。数据与设置 → Web 访问 → 其他设备 同源（device_access_list），吊销复用同一命令。
// 在线判定：最近 2 分钟内有过令牌请求（后端每分钟至多记录一次活跃，见 deviceAccessFormat）。
import { useTranslation } from "react-i18next";
import { MoreHorizontal, Smartphone } from "lucide-react";
import { toast } from "@/components/ui/toast";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { navigateToSettings } from "@/components/settings/settingsNavigation";
import { revokeDeviceAccess, type DeviceAccessRecord } from "@/services/deviceService";
import { nativeConfirm } from "@/services/nativeDialog";
import { useSettingsStore } from "@/stores";
import { getErrorMessage } from "@/utils";
import { useActivityText } from "./DeviceAccessRow";
import { useDeviceAccessList } from "./useDeviceAccessList";

/** 侧栏可见时 30 秒重读一次，让在线点与「x 分钟前」跟上时间。 */
const POLL_MS = 30_000;

type AccessGate = "ok" | "webDisabled" | "devicesNotAllowed";

function openClientSettings(gate: AccessGate) {
  navigateToSettings({
    paneId: "web-access",
    targetSectionId: gate === "webDisabled" ? "web-access-root" : "web-access-clients",
  });
}

function LinkButton({ children, onClick, testId }: { children: React.ReactNode; onClick: () => void; testId?: string }) {
  return (
    <button
      type="button"
      data-testid={testId}
      className="self-start rounded-md px-2 py-1 text-xs font-medium text-[var(--app-accent)] transition-colors hover:bg-[var(--app-hover)]"
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function ClientRow({ record, now, onRevoke }: { record: DeviceAccessRecord; now: number; onRevoke: () => void }) {
  const { t } = useTranslation(["sidebar", "settings"]);
  const activity = useActivityText(record, now);
  const expiry = record.expired
    ? t("settings:deviceAccess.expiry.expired")
    : record.expiresAt
      ? t("settings:deviceAccess.expiry.until", { date: new Date(record.expiresAt).toLocaleDateString() })
      : t("settings:deviceAccess.expiry.neverShort");

  return (
    <div
      className="flex min-w-0 items-start gap-2 rounded-lg px-2 py-1.5 transition-colors hover:bg-[var(--app-hover)]"
      data-testid={`connected-client-${record.id}`}
    >
      <div className="relative mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center">
        <Smartphone className="h-4 w-4 text-[var(--app-text-secondary)]" />
        {activity.online ? (
          <span
            aria-hidden="true"
            className="absolute -bottom-0.5 -right-0.5 h-2 w-2 rounded-full border border-[var(--app-sidebar-bg)] bg-[var(--app-status-success)]"
          />
        ) : null}
      </div>
      <div className="min-w-0 flex-1 text-[length:var(--text-micro)] text-[var(--app-text-tertiary)]">
        <div className="flex min-w-0 items-center gap-1.5">
          <span className="truncate text-[13px] font-medium text-[var(--app-text-primary)]">{record.name}</span>
          <span
            data-testid="connected-client-activity"
            className={`ml-auto shrink-0 ${activity.online ? "text-[var(--app-status-success)]" : ""}`}
          >
            {activity.text}
          </span>
        </div>
        <div className="truncate">
          <code>{record.hint}…</code>
          {" · "}
          {t("devices.access.pairedAt", { date: new Date(record.createdAt).toLocaleDateString() })}
        </div>
        <div className={`truncate ${record.expired ? "text-[var(--app-status-danger)]" : ""}`}>{expiry}</div>
      </div>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            aria-label={t("devices.clients.actions", { name: record.name })}
            className="flex h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-[var(--app-active)]"
          >
            <MoreHorizontal className="h-3.5 w-3.5 text-[var(--app-text-secondary)]" />
          </button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuItem onSelect={onRevoke} className="text-[var(--app-status-danger)]">
            {t("devices.access.revoke")}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}

export default function ConnectedClientsSection() {
  const { t } = useTranslation("sidebar");
  const webAccess = useSettingsStore((s) => s.settings?.webAccess);
  const { records, error, now, reload } = useDeviceAccessList({ pollMs: POLL_MS });
  // 设置还没读到时不下结论，避免一闪而过的「未开启」
  const gate: AccessGate = !webAccess || webAccess.enabled
    ? (webAccess && !webAccess.allowDevices ? "devicesNotAllowed" : "ok")
    : "webDisabled";
  const list = records ?? [];

  const revoke = async (record: DeviceAccessRecord) => {
    if (!(await nativeConfirm(t("devices.access.revokeConfirm", { name: record.name })))) return;
    try {
      await revokeDeviceAccess(record.id);
    } catch (reason) {
      toast.error(getErrorMessage(reason));
    }
    await reload();
  };

  return (
    <section className="mt-3 flex flex-col gap-1" aria-label={t("devices.clients.title")} data-testid="connected-clients">
      <div className="flex items-center gap-1.5 px-1">
        <span className="text-[length:var(--text-micro)] font-medium text-[var(--app-text-secondary)]">
          {t("devices.clients.title")}
        </span>
        {list.length > 0 ? (
          <span className="text-[length:var(--text-micro)] tabular-nums text-[var(--app-text-tertiary)]">{list.length}</span>
        ) : null}
      </div>

      {gate !== "ok" ? (
        <div className="mx-1 flex flex-col gap-1 rounded-lg border border-[var(--app-border)] px-3 py-2 text-xs leading-relaxed text-[var(--app-text-secondary)]" data-testid="connected-clients-gate">
          <p>{t(`devices.clients.${gate}`)}</p>
          <LinkButton onClick={() => openClientSettings(gate)}>{t("devices.clients.openSettings")}</LinkButton>
        </div>
      ) : null}

      {error && records === null ? (
        <p className="px-2 text-xs text-[var(--app-status-danger)]">{t("devices.clients.loadFailed", { error })}</p>
      ) : list.length === 0 && records !== null && gate === "ok" ? (
        <div
          className="mx-1 flex flex-col gap-2 rounded-lg border border-dashed border-[var(--app-border)] px-3 py-3 text-xs leading-relaxed text-[var(--app-text-tertiary)]"
          data-testid="connected-clients-empty"
        >
          <p>{t("devices.clients.empty")}</p>
          <LinkButton onClick={() => openClientSettings("ok")} testId="connected-clients-pair">
            {t("devices.clients.goPair")}
          </LinkButton>
        </div>
      ) : (
        list.map((record) => (
          <ClientRow key={record.id} record={record} now={now} onRevoke={() => void revoke(record)} />
        ))
      )}
    </section>
  );
}
