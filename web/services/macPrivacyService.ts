// macOS 隐私保护（TCC）：完全磁盘访问权限探测 + 打开系统设置面板。
// 非 Tauri（Web 模式）与非 macOS 一律返回 null，调用方据此不显示任何提示。
import { invokeIfTauri } from "./runtime";

export type FullDiskAccess = "granted" | "denied" | "unknown";

export interface MacPrivacyStatus {
  fullDiskAccess: FullDiskAccess;
  /** 终端后台服务是上次 CC-Panes 运行留下的：它新开的会话的隐私授权不记在 CC-Panes 名下。 */
  daemonAttributionDrifted: boolean;
}

export async function getMacPrivacyStatus(): Promise<MacPrivacyStatus | null> {
  const status = await invokeIfTauri<MacPrivacyStatus | null>("get_macos_privacy_status");
  return status ?? null;
}

export async function openFullDiskAccessSettings(): Promise<void> {
  await invokeIfTauri<void>("open_macos_full_disk_access_settings");
}
