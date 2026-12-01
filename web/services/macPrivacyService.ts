// macOS 隐私保护（TCC）：完全磁盘访问权限 / 辅助功能的探测，以及打开对应的系统设置面板。
// 非 Tauri（Web 模式）与非 macOS 一律返回 null，调用方据此不显示任何提示。
import { invokeIfTauri } from "./runtime";

export type FullDiskAccess = "granted" | "denied" | "unknown";

export interface MacPrivacyStatus {
  fullDiskAccess: FullDiskAccess;
  /** 终端后台服务是上次 CC-Panes 运行留下的：它新开的会话的隐私授权不记在 CC-Panes 名下。 */
  daemonAttributionDrifted: boolean;
  /** 「辅助功能」：会话里的 CLI 用 osascript / 自动化工具控制键盘鼠标、操作其他 App 时需要。旧后端缺省。 */
  accessibility?: boolean;
}

export async function getMacPrivacyStatus(): Promise<MacPrivacyStatus | null> {
  const status = await invokeIfTauri<MacPrivacyStatus | null>("get_macos_privacy_status");
  return status ?? null;
}

export async function openFullDiskAccessSettings(): Promise<void> {
  await invokeIfTauri<void>("open_macos_full_disk_access_settings");
}

export async function openAccessibilitySettings(): Promise<void> {
  await invokeIfTauri<void>("open_macos_accessibility_settings");
}

/** 让系统弹「想要控制这台电脑」并把 CC-Panes 加进辅助功能列表；返回当前是否已授权。 */
export async function requestAccessibilityAccess(): Promise<boolean> {
  return (await invokeIfTauri<boolean>("request_macos_accessibility_access")) === true;
}
