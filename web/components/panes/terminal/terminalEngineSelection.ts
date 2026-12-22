// 新建终端时按设置选引擎（terminal.terminalEngine：xterm 默认 / ghostty 实验）。
// 只在 init 时读一次：改设置只影响之后新建的终端，已打开的终端不重建。
// 实验引擎加载 / 自检失败时回退 xterm，并给出可见提示（不留白屏）。
import type { TFunction } from "i18next";
import { toast } from "@/components/ui/toast";
import { useSettingsStore } from "@/stores";
import { loadPreferredTerminalEngineFactory, type TerminalEngineFactory } from "./engine";

let fallbackNoticeShown = false;

export function loadTerminalEngineForNewTerminal(
  t: TFunction<"panes">,
  debugLog: (event: string, payload?: Record<string, unknown>) => void,
): Promise<TerminalEngineFactory> {
  const preferred = useSettingsStore.getState().settings?.terminal.terminalEngine;
  return loadPreferredTerminalEngineFactory(preferred, (kind, error) => {
    const message = error instanceof Error ? error.message : String(error);
    debugLog("engine.fallback", { kind, error: message });
    console.warn(`[TerminalView] ${kind} engine unavailable, falling back to xterm:`, error);
    // 一次会话只提示一次：同时打开多个终端时不刷屏。
    if (fallbackNoticeShown) return;
    fallbackNoticeShown = true;
    toast.error(t("terminalEngineFallback", { engine: kind, error: message }));
  });
}

/** 测试用：复位「已提示」标记。 */
export function resetTerminalEngineFallbackNotice(): void {
  fallbackNoticeShown = false;
}
