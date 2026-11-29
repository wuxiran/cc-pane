// 面板内容聚焦的统一入口：用户主动导航（键盘切面板、侧边栏/通知/桌宠跳转）后，
// 把键盘焦点移进目标面板当前激活 tab 的内容区。
//
// 为什么需要：store 的 setActivePane/selectTab 只改「激活面板」指针（高亮边框跟着变），
// DOM 焦点仍留在旧终端的 xterm textarea 里，键盘输入继续进旧面板。
//
// 设计：
// - 只由调用方显式请求（requestPaneContentFocus），被动激活（会话恢复、后台布局恢复、
//   MCP 自动落位）不调用，因此不会抢焦点。
// - 解析目标：终端 tab → 激活的分屏 leaf（activeTerminalPaneId，失效回退首个 leaf），
//   经 Panel 注册的终端聚焦器调 xterm.focus()；拿不到 xterm（Chat 视图模式等）时
//   在 leaf 内找可聚焦主体。其他 tab → 先找 `data-pane-focus-target` 标记（如 Agent Chat
//   输入框），再找 textarea / contenteditable / iframe，都没有就聚焦 tab 容器本身。
// - 挂起重试：目标还没挂载（刚切布局、终端 restoring、Suspense 懒加载）时，先把焦点放到
//   tab 容器上（让旧终端失焦，输入不会继续进旧面板），之后按固定间隔重试直到截止时间，
//   到点安全放弃，不抛错。
// - 放弃条件：目标面板/tab 不再激活、用户在目标面板外按下指针、焦点落进了目标面板外的
//   模态对话框（不与 focus trap 拉锯）、新的聚焦请求覆盖。
import { usePanesStore } from "@/stores";
import type { Tab, TerminalPaneNode } from "@/types";
import type { Panel } from "@/types/pane";

/** 终端聚焦器：由 Panel 注册，按 tabId + leafId 找到 TerminalView 句柄调 focus()。 */
export type PaneTerminalFocuser = (tabId: string, leafId: string) => void;

export interface PaneContentFocusOptions {
  /** 指定 tab；缺省取面板当前激活 tab。请求期间该 tab 不再激活即放弃。 */
  tabId?: string;
}

const RETRY_INTERVAL_MS = 50;
const FOCUS_DEADLINE_MS = 3000;
const FALLBACK_SELECTOR = 'textarea, [contenteditable="true"], [contenteditable=""], iframe, webview';
const MODAL_SELECTOR = '[role="dialog"][aria-modal="true"], [role="alertdialog"]';

const terminalFocusers = new Map<string, PaneTerminalFocuser>();

interface PendingFocus {
  paneId: string;
  tabId: string;
  deadline: number;
  timer: number | null;
  frame: number | null;
  onPointerDown: (event: Event) => void;
}

let pending: PendingFocus | null = null;

/** Panel 挂载时注册本面板的终端聚焦器；返回注销函数（只注销自己注册的那份）。 */
export function registerPaneTerminalFocuser(paneId: string, focuser: PaneTerminalFocuser): () => void {
  terminalFocusers.set(paneId, focuser);
  return () => {
    if (terminalFocusers.get(paneId) === focuser) terminalFocusers.delete(paneId);
  };
}

/** 取消挂起中的聚焦请求（幂等）。 */
export function cancelPaneContentFocus(): void {
  if (!pending) return;
  const current = pending;
  pending = null;
  if (current.timer !== null) window.clearTimeout(current.timer);
  if (current.frame !== null) cancelFrame(current.frame);
  document.removeEventListener("pointerdown", current.onPointerDown, true);
}

/**
 * 请求把键盘焦点移进 paneId 面板的激活 tab 内容。只应在用户主动导航时调用。
 * 首次尝试在下一帧（等 React 提交 store 变更后的 DOM）；失败则挂起重试。
 */
export function requestPaneContentFocus(paneId: string, options: PaneContentFocusOptions = {}): void {
  if (typeof document === "undefined" || typeof window === "undefined") return;
  cancelPaneContentFocus();
  const panel = findPanel(paneId);
  const tabId = options.tabId ?? panel?.activeTabId;
  if (!tabId) return;

  const request: PendingFocus = {
    paneId,
    tabId,
    deadline: Date.now() + FOCUS_DEADLINE_MS,
    timer: null,
    frame: null,
    onPointerDown: (event) => {
      const target = event.target instanceof Node ? event.target : null;
      const root = findPaneElement(paneId);
      if (!target || !root || !root.contains(target)) cancelPaneContentFocus();
    },
  };
  pending = request;
  document.addEventListener("pointerdown", request.onPointerDown, true);
  request.frame = requestFrame(() => {
    request.frame = null;
    runAttempt(request);
  });
}

function runAttempt(request: PendingFocus): void {
  if (pending !== request) return;
  let outcome: AttemptOutcome;
  try {
    outcome = attemptFocus(request.paneId, request.tabId);
  } catch (error) {
    console.warn("[pane-focus] focus attempt failed", error);
    outcome = "abandon";
  }
  if (outcome !== "retry" || Date.now() >= request.deadline) {
    cancelPaneContentFocus();
    return;
  }
  request.timer = window.setTimeout(() => {
    request.timer = null;
    runAttempt(request);
  }, RETRY_INTERVAL_MS);
}

type AttemptOutcome = "done" | "retry" | "abandon";

function attemptFocus(paneId: string, tabId: string): AttemptOutcome {
  const store = usePanesStore.getState();
  const panel = findPanel(paneId);
  if (store.activePaneId !== paneId || !panel || panel.activeTabId !== tabId) return "abandon";
  const tab = panel.tabs.find((item) => item.id === tabId);
  if (!tab) return "abandon";

  const root = findPaneElement(paneId);
  const active = document.activeElement;
  if (active && root && !root.contains(active) && active.closest(MODAL_SELECTOR)) return "abandon";
  if (!root) return "retry";
  const tabEl = findByData(root, "[data-pane-tab-id]", "paneTabId", tabId);
  if (!tabEl) return "retry";

  if (tab.contentType === "terminal" && tab.terminalRootPane) {
    if (focusTerminalLeaf(paneId, tab, tabEl)) return "done";
  } else if (focusGenericContent(tabEl)) {
    return "done";
  }
  // 目标还没就绪：先让焦点离开旧面板（落到 tab 容器上），继续挂起重试。
  if (!tabEl.contains(document.activeElement)) focusElement(tabEl, true);
  return "retry";
}

function focusTerminalLeaf(paneId: string, tab: Tab, tabEl: HTMLElement): boolean {
  const leafId = resolveTerminalLeafId(tab);
  if (!leafId) return false;
  const leafEl = findByData(tabEl, "[data-flow-leaf-id]", "flowLeafId", leafId);
  if (!leafEl) return false;
  if (isFocusedWithin(leafEl)) return true;
  terminalFocusers.get(paneId)?.(tab.id, leafId);
  if (isFocusedWithin(leafEl)) return true;
  // Chat 视图模式下 xterm 被 hidden，聚焦器无效 → 聚焦 leaf 内的可见主体（Chat 输入框）。
  const fallback = findFocusableTarget(leafEl);
  return fallback ? focusElement(fallback) && isFocusedWithin(leafEl) : false;
}

function focusGenericContent(tabEl: HTMLElement): boolean {
  const active = document.activeElement;
  if (active && active !== tabEl && tabEl.contains(active)) return true;
  const target = findFocusableTarget(tabEl);
  return target ? focusElement(target) && isFocusedWithin(tabEl) : false;
}

function findFocusableTarget(scope: HTMLElement): HTMLElement | null {
  const marked = Array.from(scope.querySelectorAll<HTMLElement>("[data-pane-focus-target]"))
    .find((el) => isUsable(el, scope));
  if (marked) return marked;
  return Array.from(scope.querySelectorAll<HTMLElement>(FALLBACK_SELECTOR))
    .find((el) => isUsable(el, scope)) ?? null;
}

function isUsable(el: HTMLElement, scope: HTMLElement): boolean {
  if ((el as HTMLTextAreaElement).disabled) return false;
  return isRenderedWithin(el, scope);
}

/** 从 el 往上走到 stop（含）为止，任一层被隐藏即视为不可用。jsdom 无布局，只看声明式隐藏。 */
function isRenderedWithin(el: HTMLElement, stop: HTMLElement | null): boolean {
  let node: HTMLElement | null = el;
  while (node) {
    if (
      node.hidden
      || node.getAttribute("aria-hidden") === "true"
      || node.classList.contains("hidden")
      || node.style.display === "none"
    ) return false;
    if (node === stop) return true;
    node = node.parentElement;
  }
  return true;
}

function focusElement(el: HTMLElement, asContainer = false): boolean {
  if (asContainer && !el.hasAttribute("tabindex")) el.setAttribute("tabindex", "-1");
  el.focus({ preventScroll: true });
  return document.activeElement === el;
}

function isFocusedWithin(scope: HTMLElement): boolean {
  const active = document.activeElement;
  return Boolean(active && active !== scope && scope.contains(active));
}

function findPanel(paneId: string): Panel | null {
  const pane = usePanesStore.getState().findPaneById(paneId);
  return pane && pane.type === "panel" ? pane : null;
}

/** 切布局 keep-alive 靠隐藏，同 id 理论上只有一个，但仍优先取未被隐藏的那份。 */
function findPaneElement(paneId: string): HTMLElement | null {
  const matches = Array.from(document.querySelectorAll<HTMLElement>("[data-pane-id]"))
    .filter((el) => el.dataset.paneId === paneId);
  return matches.find((el) => isRenderedWithin(el, null)) ?? null;
}

function findByData(scope: HTMLElement, selector: string, key: string, value: string): HTMLElement | null {
  return Array.from(scope.querySelectorAll<HTMLElement>(selector))
    .find((el) => el.dataset[key] === value) ?? null;
}

function resolveTerminalLeafId(tab: Tab): string | null {
  const root = tab.terminalRootPane;
  if (!root) return null;
  const leaves: string[] = [];
  collectLeafIds(root, leaves);
  if (tab.activeTerminalPaneId && leaves.includes(tab.activeTerminalPaneId)) return tab.activeTerminalPaneId;
  return leaves[0] ?? null;
}

function collectLeafIds(node: TerminalPaneNode, out: string[]): void {
  if (node.type === "leaf") {
    out.push(node.id);
    return;
  }
  for (const child of node.children) collectLeafIds(child, out);
}

// DOM 原生方法不能裸引用赋值（Illegal invocation），统一用箭头函数包一层。
function requestFrame(callback: () => void): number {
  if (typeof window.requestAnimationFrame === "function") {
    return window.requestAnimationFrame(() => callback());
  }
  return window.setTimeout(() => callback(), 0);
}

function cancelFrame(id: number): void {
  if (typeof window.cancelAnimationFrame === "function") {
    window.cancelAnimationFrame(id);
    return;
  }
  window.clearTimeout(id);
}
