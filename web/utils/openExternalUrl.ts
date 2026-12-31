import { openUrl } from "@tauri-apps/plugin-opener";
import { isTauriRuntime } from "@/services/runtime";
import { handleErrorSilent } from "./errorHandler";

/** 外链：桌面走 opener，浏览器壳用新窗口 */
export async function openExternalUrl(url: string): Promise<void> {
  try {
    if (isTauriRuntime()) await openUrl(url);
    else window.open(url, "_blank", "noopener,noreferrer");
  } catch (error) {
    handleErrorSilent(error, "open external url");
  }
}
