// macOS 隐私提示的本机偏好（「不再提示」）与受保护目录判定。纯前端、不进设置/后端。

const DISMISS_KEY = "cc-panes.macPrivacyHint.dismissed.v1";

export function isMacPrivacyHintDismissed(): boolean {
  try {
    return window.localStorage.getItem(DISMISS_KEY) === "1";
  } catch {
    return false;
  }
}

export function dismissMacPrivacyHint(): void {
  try {
    window.localStorage.setItem(DISMISS_KEY, "1");
  } catch {
    // 存不下就只在本次会话里隐藏
  }
}

// 受 TCC「文件和文件夹」保护的位置：CLI 首次访问会在电脑屏幕上弹系统确认框。
const PROTECTED_HOME_DIRS = ["Desktop", "Documents", "Downloads", "Library/Mobile Documents"];

/** 路径是否位于 macOS 受保护目录（桌面/文稿/下载/iCloud Drive/外接或网络卷）。 */
export function isMacProtectedPath(path: string): boolean {
  const normalized = path.replace(/\/+$/, "");
  if (/^\/Volumes\/[^/]+/.test(normalized)) return true;
  const home = /^\/Users\/[^/]+\/(.+)$/.exec(normalized);
  if (!home) return false;
  const rest = home[1];
  return PROTECTED_HOME_DIRS.some((dir) => rest === dir || rest.startsWith(`${dir}/`));
}
