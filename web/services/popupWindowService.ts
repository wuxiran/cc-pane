/**
 * 弹出窗口服务 - 管理终端标签弹出为独立系统窗口
 */

import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { CliTool, LaunchProviderSelection } from "@/types";
import { invokeIfTauri, isTauriRuntime } from "./runtime";

export interface PopupTabData {
  tabId: string;
  paneId: string;
  /** null = 前端首次挂载时自建会话（F1 快捷终端走此路径） */
  sessionId: string | null;
  projectPath: string;
  title: string;
  /** "quick" = F1 全局快捷终端（Quake 式下拉）；缺省 = 普通 tab 弹出窗口 */
  mode?: "quick";
  workspaceName?: string;
  providerId?: string;
  providerAccountId?: string;
  modelId?: string;
  providerSelection?: LaunchProviderSelection;
  launchProfileId?: string;
  workspacePath?: string;
  /** 会话里跑的 CLI：决定渲染管线（claude/codex 的输出留在主缓冲区），缺了历史会显示不出来 */
  cliTool?: CliTool;
  launchClaude?: boolean;
}

/** 已弹出的 tabId -> window label 映射 */
const poppedTabs = new Map<string, string>();

/** 弹出标签为独立窗口 */
export async function popOutTab(data: PopupTabData): Promise<void> {
  if (!isTauriRuntime()) {
    throw new Error("Pop-out windows are only available in the desktop app");
  }
  const label = `popup-${data.tabId}`;
  const tabDataJson = JSON.stringify(data);
  await invokeIfTauri("create_popup_terminal_window", {
    tabData: tabDataJson,
    label,
  });
  poppedTabs.set(data.tabId, label);
}

/** 检查标签是否已弹出 */
export function isTabPoppedOut(tabId: string): boolean {
  return poppedTabs.has(tabId);
}

/**
 * 把已弹出的 tab 所在的独立窗口唤到前台（docs/105 F7.3）。
 *
 * 返回 true 表示窗口确实被聚焦；false 表示窗口已不存在（关闭事件丢失、用户直接
 * 点了系统标题栏的关闭按钮等），调用方据此自愈。Web 运行时没有多窗口，恒 false。
 */
export async function focusPoppedOutTab(tabId: string): Promise<boolean> {
  const label = poppedTabs.get(tabId);
  if (!label) return false;
  if (!isTauriRuntime()) return false;
  try {
    const focused = await invokeIfTauri<boolean>("focus_popup_terminal_window", { label });
    return focused === true;
  } catch (err) {
    // 聚焦失败不应该让通知点击整个炸掉：交回调用方走主窗口内定位的回退路径。
    console.error("[popupWindowService] Failed to focus popup window:", err);
    return false;
  }
}

/** 标记标签已回收 */
export function markTabReclaimed(tabId: string): void {
  poppedTabs.delete(tabId);
}

/**
 * 关闭已弹出 tab 的独立窗口，把终端「放回」主窗口（通知卡「去布局」）。
 *
 * 只关窗，不碰回收态：调用方紧接着要同步做两份真相的回收（store `markTabReclaimed`
 * 递增 reclaimKey 让主窗口重挂 TerminalView + 本服务的 label 映射），
 * 先关窗再回收，主窗口重挂时弹出窗口那份视图已卸载，不会两边同时挂着同一条会话。
 * 关窗触发的 `popup-window-closing` 事件随后到达时映射已清，监听方查不到即无操作。
 * 关闭失败（窗口已不在等）只记录，不抛：回收照样进行。
 */
export async function closePoppedOutTabWindow(tabId: string): Promise<void> {
  const label = poppedTabs.get(tabId);
  if (!label || !isTauriRuntime()) return;
  try {
    const win = await WebviewWindow.getByLabel(label);
    await win?.close();
  } catch (err) {
    console.warn("[popupWindowService] Failed to close popup window:", err);
  }
}

/** 获取所有已弹出标签的 tabId -> windowLabel 映射副本 */
export function getPoppedTabs(): Map<string, string> {
  return new Map(poppedTabs);
}

/** 弹出窗口启动后从 Rust PopupDataStore 获取 tabData（one-shot，带重试） */
export async function getPopupTabData(): Promise<PopupTabData | null> {
  if (!isTauriRuntime()) return null;
  // 重试机制：WebView JS 可能在 Rust 写入数据之前就执行
  for (let i = 0; i < 5; i++) {
    const raw = await invokeIfTauri<string | null>("get_popup_tab_data");
    if (raw) {
      try {
        return JSON.parse(raw) as PopupTabData;
      } catch {
        console.error("[popupWindowService] Failed to parse tab data:", raw);
        return null;
      }
    }
    if (i < 4) await new Promise((r) => setTimeout(r, 200));
  }
  return null;
}
