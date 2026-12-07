// 手机 ⇄ 电脑文件传输（docs/119）。桌面端走 Tauri 命令（读写共享的 `<data>/transfers/`），
// 浏览器里的 Web 端走 cc-panes-web 的 `/api/transfers*`。
import type { UnlistenFn } from "@tauri-apps/api/event";
import type { Transfer } from "@/types/transfer";
import { apiDelete, apiGet, apiJson, invokeOrApi } from "./apiClient";
import { listenIfTauri } from "./runtime";

/** 记录有变化（新上传 / 手机确认收到 / 删除）时桌面后端发的事件。 */
export const TRANSFERS_CHANGED_EVENT = "transfers-changed";

export function listTransfers(): Promise<Transfer[]> {
  return invokeOrApi<Transfer[]>("transfer_list", undefined, async () => {
    const result = await apiGet<{ transfers: Transfer[] }>("/api/transfers");
    return result.transfers ?? [];
  });
}

export interface SendToPhoneOptions {
  /** 不传 = 所有已配对设备 */
  deviceId?: string | null;
  note?: string | null;
}

export function sendToPhone(path: string, options: SendToPhoneOptions = {}): Promise<Transfer> {
  const deviceId = options.deviceId ?? null;
  const note = options.note ?? null;
  return invokeOrApi<Transfer>("transfer_send_to_phone", { path, deviceId, note }, () =>
    apiJson<Transfer>("/api/transfers", "POST", { path, deviceId, note, sender: "desktop" }),
  );
}

export function deleteTransfer(id: string): Promise<void> {
  return invokeOrApi<void>("transfer_delete", { id }, () =>
    apiDelete(`/api/transfers/${encodeURIComponent(id)}`),
  ).then(() => undefined);
}

export function onTransfersChanged(handler: () => void): Promise<UnlistenFn> {
  return listenIfTauri<null>(TRANSFERS_CHANGED_EVENT, () => handler());
}

/** 1.2 MB / 980 KB / 12 B（与后端 human_size 同口径）。 */
export function formatTransferSize(bytes: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  if (unit === 0) return `${bytes} B`;
  return `${value >= 100 ? value.toFixed(0) : value.toFixed(1)} ${units[unit]}`;
}
