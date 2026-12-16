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
/**
 * 每次弹出递增的代号：label 恒为 `popup-<tabId>`，区分不了「旧窗口」与「同一 tab 重新弹出的新窗口」。
 * 异步回收在 await 关窗期间若遇到重新弹出，凭代号变化放弃清理，不误伤新窗口的归属。
 */
const popGenerations = new Map<string, number>();
/** 弹出窗口里显示的那条会话：分屏 tab 只弹一格，同 tab 的其他会话不在窗口里。 */
const popSessions = new Map<string, string | null>();

/** 弹出窗口承载的会话 id；未弹出 / 未知返回 null。 */
export function getPoppedOutSessionId(tabId: string): string | null {
  return poppedTabs.has(tabId) ? popSessions.get(tabId) ?? null : null;
}
let popGenerationSeq = 0;

/** 当前弹出代号；未弹出返回 null。 */
export function getPopupGeneration(tabId: string): number | null {
  return poppedTabs.has(tabId) ? popGenerations.get(tabId) ?? null : null;
}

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
  popGenerations.set(data.tabId, ++popGenerationSeq);
  popSessions.set(data.tabId, data.sessionId);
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

/**
 * 标记标签已回收。传 `generation` 时只在代号仍匹配时清理（异步回收方用来确认身份，
 * 避免清掉期间重新弹出的新窗口）；不传保持原语义。
 */
export function markTabReclaimed(tabId: string, generation?: number): void {
  if (generation !== undefined && getPopupGeneration(tabId) !== generation) return;
  poppedTabs.delete(tabId);
}

const CLOSE_CONFIRM_TIMEOUT_MS = 3_000;
const CLOSE_POLL_INTERVAL_MS = 50;

/**
 * 关闭已弹出 tab 的独立窗口，并**确认它真的没了**才返回 true（通知卡「去布局」）。
 *
 * `WebviewWindow.close()` 只是排队一个关闭请求，真正销毁在之后的事件循环里；
 * 弹出窗口没死透就让主窗口重挂 TerminalView，会出现两个视图同挂一条 PTY。
 * 所以关窗后轮询窗口是否还在，直到确认消失或超时。
 *
 * 返回 false = 结果不明（close 报错 / 超时仍在 / 非桌面运行时）：调用方必须保留弹出归属，
 * 不得回收。只关窗、不碰回收态——回收由调用方在确认后做。
 */
export async function closePoppedOutTabWindow(
  tabId: string,
  timeoutMs: number = CLOSE_CONFIRM_TIMEOUT_MS,
): Promise<boolean> {
  // 映射丢了（store 仍认为弹出）也按约定 label 查：窗口确实不在就能确认缺席、正常回收。
  const label = poppedTabs.get(tabId) ?? `popup-${tabId}`;
  if (!isTauriRuntime()) return false;
  try {
    const win = await WebviewWindow.getByLabel(label);
    if (!win) return true; // 窗口早已不在（关闭事件丢失）：确认缺席
    await win.close();
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      if (!(await WebviewWindow.getByLabel(label))) return true;
      if (Date.now() >= deadline) return false;
      await new Promise((resolve) => setTimeout(resolve, CLOSE_POLL_INTERVAL_MS));
    }
  } catch (err) {
    console.warn("[popupWindowService] Failed to close popup window:", err);
    return false;
  }
}

/**
 * 弹出窗口是否**确认不存在**。只有成功查询且查不到才返回 true；查询报错 / 非桌面运行时
 * 返回 false——聚焦失败不等于窗口没了，不能据此回收（否则会与仍活着的弹出窗口同挂 PTY）。
 */
export async function isPopupWindowAbsent(tabId: string): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  const label = poppedTabs.get(tabId) ?? `popup-${tabId}`;
  try {
    return (await WebviewWindow.getByLabel(label)) === null;
  } catch (err) {
    console.warn("[popupWindowService] Failed to query popup window:", err);
    return false;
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
