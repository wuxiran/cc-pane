// 「其他设备」里的传输记录（docs/119）：电脑 → 手机（文件树「发到手机」/ Agent / 命令行）
// 与手机 → 电脑（App 里选文件 / 分享到 CC-Panes）两个方向，7 天后自动清理记录（不删文件）。
// 桌面端监听 `transfers-changed`（新上传、手机确认收到、删除）即时刷新。
import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowDownLeft, ArrowUpRight, ClipboardCopy, FolderOpen, X } from "lucide-react";
import { toast } from "@/components/ui/toast";
import { Button } from "@/components/ui/button";
import { SettingsBlock, SettingsHint, SettingsRow } from "@/components/settings/layout";
import { filePreviewService, canUseLocalFileActions } from "@/services/filePreviewService";
import {
  deleteTransfer,
  formatTransferSize,
  listTransfers,
  onTransfersChanged,
} from "@/services/transferService";
import type { DeviceAccessRecord } from "@/services/deviceService";
import type { Transfer } from "@/types/transfer";
import { getErrorMessage } from "@/utils";

export function useTransfers() {
  const [transfers, setTransfers] = useState<Transfer[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const reload = useCallback(async () => {
    try {
      setTransfers(await listTransfers());
      setError(null);
    } catch (reason) {
      setError(getErrorMessage(reason));
    }
  }, []);
  useEffect(() => {
    void reload();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void onTransfersChanged(() => void reload()).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    const onFocus = () => void reload();
    window.addEventListener("focus", onFocus);
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener("focus", onFocus);
    };
  }, [reload]);
  return { transfers, error, reload };
}

interface TransferHistoryListProps {
  /** 已配对设备：把 targetDeviceId / 收件设备显示成名字 */
  devices: DeviceAccessRecord[];
}

export default function TransferHistoryList({ devices }: TransferHistoryListProps) {
  const { t } = useTranslation("sidebar");
  const { transfers, error, reload } = useTransfers();

  const remove = async (transfer: Transfer) => {
    try {
      await deleteTransfer(transfer.id);
    } catch (reason) {
      toast.error(getErrorMessage(reason));
    }
    void reload();
  };

  const list = transfers ?? [];
  return (
    <>
      <SettingsBlock className="flex flex-col gap-0.5 py-2.5">
        <span className="text-[length:var(--text-row)] font-medium text-[var(--app-text-primary)]" data-testid="transfer-history">
          {t("devices.transfers.title")}
        </span>
        <SettingsHint>{t("devices.transfers.description")}</SettingsHint>
      </SettingsBlock>
      {list.length === 0 ? (
        <SettingsBlock className="py-3">
          <SettingsHint className={error ? "text-[var(--app-status-danger)]" : undefined}>
            {error ? t("devices.transfers.loadFailed", { error }) : t("devices.transfers.empty")}
          </SettingsHint>
        </SettingsBlock>
      ) : list.map((transfer) => (
        <TransferRow key={transfer.id} transfer={transfer} devices={devices} onRemove={() => void remove(transfer)} />
      ))}
    </>
  );
}

function deviceName(devices: DeviceAccessRecord[], id: string | null | undefined): string | null {
  if (!id) return null;
  return devices.find((device) => device.id === id)?.name ?? null;
}

function TransferRow({
  transfer,
  devices,
  onRemove,
}: {
  transfer: Transfer;
  devices: DeviceAccessRecord[];
  onRemove: () => void;
}) {
  const { t } = useTranslation("sidebar");
  const toPhone = transfer.direction === "toPhone";
  const when = new Date(transfer.createdAt).toLocaleString();
  const size = formatTransferSize(transfer.size);

  let route: string;
  let status: string;
  if (toPhone) {
    const target = deviceName(devices, transfer.targetDeviceId) ?? t("devices.transfers.allDevices");
    route = t("devices.transfers.toPhone", { target });
    const received = (transfer.deliveredTo ?? [])
      .map((id) => deviceName(devices, id))
      .filter((name): name is string => Boolean(name));
    status = transfer.delivered
      ? received.length > 0
        ? t("devices.transfers.deliveredTo", { names: received.join("、") })
        : t("devices.transfers.delivered")
      : t("devices.transfers.pending");
  } else {
    const source = transfer.senderLabel?.trim() || t("devices.transfers.unknownDevice");
    route = t("devices.transfers.fromPhone", { source });
    status = t("devices.transfers.received");
  }

  const localPath = !toPhone && canUseLocalFileActions(transfer.path);
  const reveal = async () => {
    try {
      await filePreviewService.runDesktopAction(transfer.path, "reveal");
    } catch (reason) {
      toast.error(getErrorMessage(reason));
    }
  };
  const copyPath = async () => {
    try {
      await navigator.clipboard.writeText(transfer.path);
      toast.success(t("devices.transfers.pathCopied"));
    } catch (reason) {
      toast.error(getErrorMessage(reason));
    }
  };

  return (
    <SettingsRow
      icon={toPhone ? ArrowUpRight : ArrowDownLeft}
      data-testid={`transfer-row-${transfer.id}`}
      title={<span className="break-all">{transfer.fileName}</span>}
      description={(
        <>
          {route}
          {" · "}
          {size}
          {" · "}
          {when}
          {" · "}
          <span
            className={toPhone && !transfer.delivered ? undefined : "text-[var(--app-status-success)]"}
            data-testid="transfer-status"
          >
            {status}
          </span>
          {transfer.note ? <span className="block">{transfer.note}</span> : null}
        </>
      )}
      control={(
        <div className="flex items-center gap-1">
          {localPath ? (
            <Button type="button" size="icon-xs" variant="ghost" aria-label={t("devices.transfers.reveal")} onClick={() => void reveal()}>
              <FolderOpen className="h-3.5 w-3.5" />
            </Button>
          ) : null}
          {!toPhone ? (
            <Button type="button" size="icon-xs" variant="ghost" aria-label={t("devices.transfers.copyPath")} onClick={() => void copyPath()}>
              <ClipboardCopy className="h-3.5 w-3.5" />
            </Button>
          ) : null}
          <Button
            type="button"
            size="icon-xs"
            variant="ghost"
            aria-label={toPhone && !transfer.delivered ? t("devices.transfers.recall") : t("devices.transfers.remove")}
            onClick={onRemove}
          >
            <X className="h-3.5 w-3.5" />
          </Button>
        </div>
      )}
    />
  );
}
