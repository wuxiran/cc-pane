import { detectAppPlatform } from "@/utils/workspaceLaunch";

/** 应用修饰键：mac 是 ⌘，其他平台是 Ctrl。mac 的 ⌃F / ⌃S 留给系统文本编辑键。 */
export function isAppModKey(event: { metaKey: boolean; ctrlKey: boolean; altKey: boolean }): boolean {
  if (event.altKey) return false;
  return detectAppPlatform() === "macos" ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
}
