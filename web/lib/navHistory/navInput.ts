/**
 * 前进 / 后退的输入来源（docs: 鼠标侧键要像浏览器一样用）：
 *
 * 1. DOM 鼠标侧键：`mouseup` 的 button 3 = 后退、4 = 前进（捕获阶段，终端上方也生效）；
 *    `mousedown` / `auxclick` 只 preventDefault，避免 WebView 自己处理；
 * 2. 键盘：macOS ⌘[ / ⌘]，Windows / Linux Alt+← / Alt+→。焦点在终端或输入框里不抢，
 *    用户把这些键绑给了别的动作时让给绑定（聚焦窗格的默认键已移到 Ctrl+Alt+方向键）；
 * 3. macOS 原生：WKWebView 不一定把侧键交给 DOM，Rust 侧 NSEvent 本地监听
 *    otherMouseUp(3/4) 与三指轻扫，发 `cc-panes://nav-back` / `nav-forward`。
 *
 * 同一次按键可能两条路都到（原生 + DOM）：同方向 150ms 内只认第一次。
 */
import { listenIfTauri } from "@/services/runtime";
import { parseKeyEvent } from "@/stores/useShortcutsStore";
import { useSettingsStore } from "@/stores/useSettingsStore";

export const NAV_BACK_EVENT = "cc-panes://nav-back";
export const NAV_FORWARD_EVENT = "cc-panes://nav-forward";
export const NAV_DEDUPE_MS = 150;

export type NavDirection = "back" | "forward";
export type NavSource = "mouse" | "keyboard" | "native";

export interface NavInputHandlers {
  back: () => void;
  forward: () => void;
  /** 测试注入时钟。 */
  now?: () => number;
  isMac?: boolean;
}

export function mouseButtonDirection(button: number): NavDirection | null {
  if (button === 3) return "back";
  if (button === 4) return "forward";
  return null;
}

/** 焦点在终端（xterm 的隐藏 textarea）、输入框、可编辑区域里：键盘导航不抢。 */
export function isTextEntryTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  if (target.closest(".xterm, [data-cc-panes-terminal-input='true']")) return true;
  if (target.closest("input, textarea, select, [contenteditable='true'], [contenteditable=''], .monaco-editor")) {
    return true;
  }
  return target instanceof HTMLElement && target.isContentEditable === true;
}

function boundToShortcut(event: KeyboardEvent): boolean {
  const combo = parseKeyEvent(event);
  if (!combo) return false;
  const bindings = useSettingsStore.getState().settings?.shortcuts.bindings;
  return Boolean(bindings && Object.values(bindings).includes(combo));
}

export function keyboardDirection(event: KeyboardEvent, isMac: boolean): NavDirection | null {
  if (event.isComposing || event.repeat) return null;
  if (isMac) {
    if (!event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return null;
    if (event.code === "BracketLeft" || event.key === "[") return "back";
    if (event.code === "BracketRight" || event.key === "]") return "forward";
    return null;
  }
  if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return null;
  if (event.key === "ArrowLeft") return "back";
  if (event.key === "ArrowRight") return "forward";
  return null;
}

function detectMac(): boolean {
  return typeof navigator !== "undefined" && /mac/i.test(navigator.platform);
}

/** 装上 DOM 与原生三路输入。返回卸载函数。 */
export function installNavInput(handlers: NavInputHandlers): () => void {
  const now = handlers.now ?? (() => performance.now());
  const isMac = handlers.isMac ?? detectMac();
  let last: { direction: NavDirection; at: number } | null = null;

  const fire = (direction: NavDirection): void => {
    const at = now();
    if (last && last.direction === direction && at - last.at < NAV_DEDUPE_MS) return;
    last = { direction, at };
    if (direction === "back") handlers.back();
    else handlers.forward();
  };

  const swallow = (event: MouseEvent): void => {
    if (!mouseButtonDirection(event.button)) return;
    event.preventDefault();
    event.stopPropagation();
  };
  const onMouseUp = (event: MouseEvent): void => {
    const direction = mouseButtonDirection(event.button);
    if (!direction) return;
    event.preventDefault();
    event.stopPropagation();
    fire(direction);
  };
  const onKeyDown = (event: KeyboardEvent): void => {
    const direction = keyboardDirection(event, isMac);
    if (!direction || isTextEntryTarget(event.target) || boundToShortcut(event)) return;
    event.preventDefault();
    event.stopPropagation();
    fire(direction);
  };

  window.addEventListener("mousedown", swallow, true);
  window.addEventListener("mouseup", onMouseUp, true);
  window.addEventListener("auxclick", swallow, true);
  // 冒泡阶段：全局快捷键（捕获阶段）先处理，被它吃掉的键不会到这里。
  window.addEventListener("keydown", onKeyDown);

  let disposed = false;
  const unlisteners: Array<() => void> = [];
  for (const [eventName, direction] of [[NAV_BACK_EVENT, "back"], [NAV_FORWARD_EVENT, "forward"]] as const) {
    void listenIfTauri<unknown>(eventName, () => fire(direction)).then((unlisten) => {
      if (disposed) unlisten();
      else unlisteners.push(unlisten);
    });
  }

  return () => {
    disposed = true;
    window.removeEventListener("mousedown", swallow, true);
    window.removeEventListener("mouseup", onMouseUp, true);
    window.removeEventListener("auxclick", swallow, true);
    window.removeEventListener("keydown", onKeyDown);
    for (const unlisten of unlisteners) unlisten();
  };
}
