// TerminalView 的模块级纯辅助：字体预热、光标样式归一、启动参数推导、
// 系统回写与提示。从 TerminalView.tsx 拆出（该文件已触到行数棘轮上限，
// 见 web/test/lineRatchet.test.ts），与同目录既有的 terminalXxx.ts 一脉。
//
// 判据：只依赖入参与全局单例、不碰组件内 ref/state 的才放这里。
import type { TerminalEngine } from "./terminal/engine/types";
import { invoke } from "@tauri-apps/api/core";

import { terminalService } from "@/services";
import { isTauriRuntime } from "@/services/runtime";
import { useTerminalStatusStore } from "@/stores";
import { liveFromAdoptionSnapshot } from "@/lib/adoptionSnapshotReuse";
import type { TerminalThemePalette } from "./terminalTheme";

export const IS_MAC =
  typeof navigator !== "undefined" && /Mac|iPhone|iPad|iPod/.test(navigator.platform);

export const IS_WINDOWS =
  typeof navigator !== "undefined" && /Win/i.test(navigator.platform);

/** [`resolveNativeMenuBlock`] 的裁决。`blocked` 为假时两个字段都无意义。 */
export interface NativeMenuBlockDecision {
  /** 是否要 preventDefault 掉原生菜单。 */
  blocked: boolean;
  /** 是否连传播一起掐断（stopPropagation + stopImmediatePropagation）。 */
  stopPropagation: boolean;
}

/**
 * macOS 终端区的原生菜单拦截决策。
 *
 * 背景：mac 的 WKWebView 会给 xterm 的 textarea 弹原生编辑菜单（查找/服务/拼写检查），
 * 右键的 pointerdown/mousedown/mouseup/auxclick 在捕获阶段整条掐掉。
 *
 * **contextmenu 本身一律放行，连 preventDefault 都不能做**——TerminalContextMenu
 * （Radix）挂在外层，靠冒泡阶段的 `onContextMenu` 打开菜单，而 Radix 的
 * `composeEventHandlers` 见到 `event.defaultPrevented` 就跳过 handleOpen。原生菜单
 * 由 Radix 打开时自己 preventDefault 压掉，不需要我们提前做。
 *
 * 踩过两次：最早连 contextmenu 一起 `stopImmediatePropagation`，事件在捕获阶段就死了；
 * 后来改成「只 preventDefault、放行传播」，Radix 照样因 defaultPrevented 不开——
 * 两种都表现为 macOS 上终端「无法右键」。
 *
 * 非 mac 平台一律不拦截：那些 WebView 不弹这个原生菜单，Radix 自己处理就够。
 */
export function resolveNativeMenuBlock(input: {
  eventType: string;
  button?: number;
  ctrlKey?: boolean;
  isMac: boolean;
}): NativeMenuBlockDecision {
  const PASS = { blocked: false, stopPropagation: false };
  const { eventType, button, ctrlKey = false, isMac } = input;
  if (!isMac) return PASS;

  // 见上：contextmenu 交给 Radix，捕获阶段不碰。
  if (eventType === "contextmenu") return PASS;
  // auxclick 本身就是菜单事件，不必看 button（右键 vs ctrl+左键都会来）。
  const isMenuEvent = eventType === "auxclick";
  // mac 惯例：ctrl + 左键 等同右键。
  const isRightButton = button === 2;
  const isCtrlLeftClick = ctrlKey && button === 0;
  if (!isMenuEvent && !isRightButton && !isCtrlLeftClick) return PASS;

  return { blocked: true, stopPropagation: true };
}

const TERMINAL_FONT_WAIT_TIMEOUT_MS = 1_500;

// Best-effort wait for the configured terminal font to be ready before the
// WebGL renderer rasterizes its first glyph atlas (otherwise the first paint
// uses a blurry fallback). `document.fonts.ready` alone only settles fonts the
// page already requested, so we also explicitly request the configured family.
// A timeout guarantees a never-resolving font load can't block the terminal.
export async function waitForTerminalFont(
  fontSize: number,
  fontFamily: string,
): Promise<void> {
  if (typeof document === "undefined" || !document.fonts) return;

  const loadFont = (async () => {
    try {
      await document.fonts.load(`${fontSize}px ${fontFamily}`);
    } catch {
      // Ignore parse/load failures; fall through to the readiness signal.
    }
    try {
      await document.fonts.ready;
    } catch {
      // Best-effort only.
    }
  })();

  const timeout = new Promise<void>((resolve) => {
    setTimeout(resolve, TERMINAL_FONT_WAIT_TIMEOUT_MS);
  });

  await Promise.race([loadFont, timeout]);
}

export type TerminalCursorStyle = "block" | "underline" | "bar";

export function setMacosTerminalNativeFocus(focused: boolean): void {
  if (!IS_MAC || !isTauriRuntime()) return;
  void invoke("set_macos_terminal_focused", { focused }).catch(() => {});
}

export function normalizeTerminalCursorStyle(value?: string | null): TerminalCursorStyle {
  return value === "underline" || value === "bar" ? value : "block";
}

export type LiveSavedSessionSource = "adoption-snapshot" | "status-cache";

/**
 * 旧会话还活着吗：优先复用认领轮的守护进程快照（世代与时效可证明有效时），
 * 否则回退读状态缓存。返回答案及来源，供恢复日志说明依据。
 */
export function resolveLiveSavedSession(savedSessionId?: string): {
  liveSessionId: string | null;
  source: LiveSavedSessionSource;
} {
  if (savedSessionId) {
    const fromSnapshot = liveFromAdoptionSnapshot(savedSessionId);
    if (fromSnapshot !== null) {
      return { liveSessionId: fromSnapshot ? savedSessionId : null, source: "adoption-snapshot" };
    }
  }
  return { liveSessionId: findLiveSavedSessionIdFromStatusCache(savedSessionId), source: "status-cache" };
}

export function findLiveSavedSessionId(savedSessionId?: string): string | null {
  return resolveLiveSavedSession(savedSessionId).liveSessionId;
}

function findLiveSavedSessionIdFromStatusCache(savedSessionId?: string): string | null {
  if (!savedSessionId) return null;
  // 读共享状态缓存（useTerminalStatusStore，由 terminal-status 事件 + 定时刷新维护），
  // 不再每个 tab 各发一次 getAllStatus IPC。重启时几十个 tab 同时挂载会并发打几十次
  // get_all_terminal_status，把后端拖住，让后续 tab 卡在进启动队列前的这个 await，
  // 导致"放约 10 个就停"的恢复 stall。同步读内存 map 不会 hang，也消除了 IPC 扇出。
  // 缓存里没有（冷启动未命中）→ 视为非 live → 走 relaunch（队列），功能不丢。
  const info = useTerminalStatusStore.getState().statusMap.get(savedSessionId);
  return info && info.status !== "exited" ? savedSessionId : null;
}

export function writeTerminalReply(
  sessionId: string | null,
  response: string,
  onError: (error: unknown) => void,
) {
  if (!sessionId) return;
  void terminalService.write(sessionId, response, { source: "system" }).catch(onError);
}

export function applyTerminalElementTheme(
  term: TerminalEngine | null,
  theme: TerminalThemePalette,
) {
  if (!term?.element) return;
  term.element.style.backgroundColor = theme.background;
  term.element.style.color = theme.foreground;
}

export function repaintTerminalWhenVisible(
  isRenderVisible: () => boolean,
  repaint: (reason: string) => void,
  reason: string,
): boolean {
  if (!isRenderVisible()) return false;
  repaint(reason);
  return true;
}
