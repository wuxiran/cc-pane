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
//   输入框），再找 textarea / contenteditable / iframe。面板没有 tab → 聚焦空态容器（或面板根）。
// - 「未挂载」与「已挂载但无可聚焦主体」分开处理：
//   · 未挂载（面板/tab 容器/终端 leaf 还没进 DOM，或 Suspense 懒加载占位
//     `data-pane-content-loading`）→ 先把焦点放到 tab 容器上（旧终端失焦），按固定间隔重试，
//     截止时间到安全放弃；
//   · 已挂载无主体（终端 Chat 只读回看、已弹出占位页、restoring/启动失败终端）→ 聚焦 tab
//     容器一次即结束，不在 3 秒内反复抢焦点。
// - 放弃条件：目标面板/tab 不再激活；任意指针按下；焦点进入目标范围外（我们自己的 focus
//   调用除外）；目标范围外的按键；焦点落进目标面板外的模态对话框（不与 focus trap 拉锯）；
//   重试期间焦点被移到 body / 旧面板 / 目标 tab 以外的地方；新的聚焦请求覆盖。
// - 弹层（Radix Popover/Dialog）里触发跳转时，弹层关闭会把焦点还给触发器，与本请求冲突：
//   在 Content 上挂 onCloseAutoFocus={preventCloseAutoFocusForPaneFocus}，仅在本次确实
//   发起了内容聚焦时阻止归还。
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
/** 请求发出后这段时间内，弹层关闭的焦点归还都视为与本请求冲突。 */
const CLOSE_AUTOFOCUS_WINDOW_MS = 1000;
const FALLBACK_SELECTOR = 'textarea, [contenteditable="true"], [contenteditable=""], iframe, webview';
// Radix Dialog 不带 aria-modal，靠 data-state="open" 识别；alertdialog 恒为模态。
export const MODAL_SELECTOR = [
  '[role="dialog"][data-state="open"]',
  '[role="dialog"][aria-modal="true"]',
  '[role="alertdialog"]',
].join(", ");

const terminalFocusers = new Map<string, PaneTerminalFocuser>();

interface PendingFocus {
  paneId: string;
  /** null = 面板没有 tab，聚焦空态容器 / 面板根。 */
  tabId: string | null;
  /** 请求时焦点所在的旧 tab 容器（或元素本身），重试期间焦点留在这里不算被别人拿走。 */
  origin: Element | null;
  deadline: number;
  attempts: number;
  /** 首帧之后才响应 keydown：触发本次请求的那次按键（Ctrl+方向键）不能把自己取消掉。 */
  armed: boolean;
  timer: number | null;
  frame: number | null;
}

type AttemptOutcome = "done" | "retry" | "abandon";

let pending: PendingFocus | null = null;
let selfFocusing = false;
let lastRequestAt = Number.NEGATIVE_INFINITY;

/** Panel 挂载时注册本面板的终端聚焦器；返回注销函数（只注销自己注册的那份）。 */
export function registerPaneTerminalFocuser(paneId: string, focuser: PaneTerminalFocuser): () => void {
  terminalFocusers.set(paneId, focuser);
  return () => {
    if (terminalFocusers.get(paneId) === focuser) terminalFocusers.delete(paneId);
  };
}

/** 是否有挂起中或刚发出的内容聚焦请求（弹层关闭时据此决定要不要归还焦点）。 */
export function isPaneContentFocusActive(): boolean {
  return pending !== null || Date.now() - lastRequestAt < CLOSE_AUTOFOCUS_WINDOW_MS;
}

/** Radix Content 的 onCloseAutoFocus：本次跳转请求了内容聚焦时，阻止弹层把焦点还给触发器。 */
export function preventCloseAutoFocusForPaneFocus(event: Event): void {
  if (isPaneContentFocusActive()) event.preventDefault();
}

/** 取消挂起中的聚焦请求（幂等）。 */
export function cancelPaneContentFocus(): void {
  if (!pending) return;
  const current = pending;
  pending = null;
  if (current.timer !== null) window.clearTimeout(current.timer);
  if (current.frame !== null) cancelFrame(current.frame);
  document.removeEventListener("pointerdown", onPointerDown, true);
  document.removeEventListener("keydown", onKeyDown, true);
  document.removeEventListener("focusin", onFocusIn, true);
}

/**
 * 请求把键盘焦点移进 paneId 面板的激活 tab 内容（无 tab 时聚焦空态）。只应在用户主动导航时调用。
 * 首次尝试在下一帧（等 React 提交 store 变更后的 DOM）；目标未挂载则挂起重试。
 */
export function requestPaneContentFocus(paneId: string, options: PaneContentFocusOptions = {}): void {
  if (typeof document === "undefined" || typeof window === "undefined") return;
  cancelPaneContentFocus();
  const panel = findPanel(paneId);
  if (!panel) return;
  const tabId = options.tabId ?? panel.activeTabId ?? null;
  const active = document.activeElement;

  const request: PendingFocus = {
    paneId,
    tabId,
    origin: active && active !== document.body ? active.closest("[data-pane-tab-id]") ?? active : null,
    deadline: Date.now() + FOCUS_DEADLINE_MS,
    attempts: 0,
    armed: false,
    timer: null,
    frame: null,
  };
  pending = request;
  lastRequestAt = Date.now();
  document.addEventListener("pointerdown", onPointerDown, true);
  document.addEventListener("keydown", onKeyDown, true);
  document.addEventListener("focusin", onFocusIn, true);
  request.frame = requestFrame(() => {
    request.frame = null;
    request.armed = true;
    runAttempt(request);
  });
}

// 用户按下指针 = 自己接管焦点，不论落在哪里都不再拽回。
function onPointerDown(): void {
  cancelPaneContentFocus();
}

function onKeyDown(event: Event): void {
  if (!pending || !pending.armed) return;
  if (!isInsideTarget(pending, event.target)) cancelPaneContentFocus();
}

function onFocusIn(event: Event): void {
  if (!pending || selfFocusing) return;
  if (!isInsideTarget(pending, event.target)) cancelPaneContentFocus();
}

/** 目标范围：有 tab 时是 tab 容器，无 tab 时是面板根。 */
function isInsideTarget(request: PendingFocus, target: EventTarget | null): boolean {
  if (!(target instanceof Node)) return false;
  const root = findPaneElement(request.paneId);
  if (!root) return false;
  const scope = request.tabId === null ? root : findTabElement(root, request.tabId);
  return Boolean(scope && scope.contains(target));
}

function runAttempt(request: PendingFocus): void {
  if (pending !== request) return;
  let outcome: AttemptOutcome;
  try {
    outcome = attemptFocus(request);
  } catch (error) {
    console.warn("[pane-focus] focus attempt failed", error);
    outcome = "abandon";
  }
  request.attempts += 1;
  if (outcome !== "retry" || Date.now() >= request.deadline) {
    cancelPaneContentFocus();
    return;
  }
  request.timer = window.setTimeout(() => {
    request.timer = null;
    runAttempt(request);
  }, RETRY_INTERVAL_MS);
}

function attemptFocus(request: PendingFocus): AttemptOutcome {
  const panel = findPanel(request.paneId);
  if (usePanesStore.getState().activePaneId !== request.paneId || !panel) return "abandon";
  const root = findPaneElement(request.paneId);
  if (isInForeignModal(root)) return "abandon";
  if (request.tabId === null) return focusEmptyPane(panel, root);

  if (panel.activeTabId !== request.tabId) return "abandon";
  const tab = panel.tabs.find((item) => item.id === request.tabId);
  if (!tab) return "abandon";
  const tabEl = root ? findTabElement(root, tab.id) : null;
  if (request.attempts > 0 && !focusStillOurs(request, tabEl)) return "abandon";
  if (!tabEl || tabEl.querySelector("[data-pane-content-loading]")) return holdFocus(tabEl);

  const result = tab.contentType === "terminal" && tab.terminalRootPane
    ? focusTerminalLeaf(request.paneId, tab, tabEl)
    : focusGenericContent(tabEl);
  if (result === "focused") return "done";
  if (result === "unmounted") return holdFocus(tabEl);
  // 已挂载但没有可聚焦主体：聚焦 tab 容器（让旧终端失焦）后结束，不再反复抢。
  if (!tabEl.contains(document.activeElement)) focusElement(tabEl, true);
  return "done";
}

/** 目标未挂载：焦点先离开旧面板（落到 tab 容器上，若容器已在），继续重试。 */
function holdFocus(tabEl: HTMLElement | null): AttemptOutcome {
  if (tabEl && !tabEl.contains(document.activeElement)) focusElement(tabEl, true);
  return "retry";
}

function focusEmptyPane(panel: Panel, root: HTMLElement | null): AttemptOutcome {
  if (panel.activeTabId) return "abandon";
  if (!root) return "retry";
  const emptyState = root.querySelector<HTMLElement>("[data-pane-empty-state]");
  const target = emptyState && isRenderedWithin(emptyState, root) ? emptyState : root;
  if (!target.contains(document.activeElement)) focusElement(target, true);
  return "done";
}

/** 焦点落进目标面板外、仍打开的模态对话框：不与 focus trap 拉锯。 */
function isInForeignModal(root: HTMLElement | null): boolean {
  const active = document.activeElement;
  if (!active || active === document.body) return false;
  if (root && root.contains(active)) return false;
  return Boolean(active.closest(MODAL_SELECTOR));
}

/** 重试期间焦点只允许停在 body、旧 tab（请求时的位置）或目标 tab 内，否则视为被别人拿走。 */
function focusStillOurs(request: PendingFocus, tabEl: HTMLElement | null): boolean {
  const active = document.activeElement;
  if (!active || active === document.body) return true;
  if (request.origin && request.origin.contains(active)) return true;
  return Boolean(tabEl && tabEl.contains(active));
}

type FocusResult = "focused" | "unmounted" | "none";

function focusTerminalLeaf(paneId: string, tab: Tab, tabEl: HTMLElement): FocusResult {
  const leafId = resolveTerminalLeafId(tab);
  if (!leafId) return "none";
  const leafEl = findByData(tabEl, "[data-flow-leaf-id]", "flowLeafId", leafId);
  if (!leafEl) return "unmounted";
  if (isFocusedWithin(leafEl)) return "focused";
  const focuser = terminalFocusers.get(paneId);
  if (focuser) withSelfFocus(() => focuser(tab.id, leafId));
  if (isFocusedWithin(leafEl)) return "focused";
  // Chat 视图模式下 xterm 被 hidden，聚焦器无效 → 聚焦 leaf 内的可见主体（Chat 输入框）。
  const fallback = findFocusableTarget(leafEl);
  return fallback && focusElement(fallback) && isFocusedWithin(leafEl) ? "focused" : "none";
}

function focusGenericContent(tabEl: HTMLElement): FocusResult {
  if (isFocusedWithin(tabEl)) return "focused";
  const target = findFocusableTarget(tabEl);
  return target && focusElement(target) && isFocusedWithin(tabEl) ? "focused" : "none";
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

/** 我们自己的 focus 调用：期间的 focusin 不触发取消。 */
function withSelfFocus(fn: () => void): void {
  selfFocusing = true;
  try {
    fn();
  } finally {
    selfFocusing = false;
  }
}

function focusElement(el: HTMLElement, asContainer = false): boolean {
  if (asContainer && !el.hasAttribute("tabindex")) el.setAttribute("tabindex", "-1");
  withSelfFocus(() => el.focus({ preventScroll: true }));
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

function findTabElement(root: HTMLElement, tabId: string): HTMLElement | null {
  return findByData(root, "[data-pane-tab-id]", "paneTabId", tabId);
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
