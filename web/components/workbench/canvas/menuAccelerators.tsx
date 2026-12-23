/**
 * 画布右键菜单的单键快捷操作：菜单开着时按菜单项右侧标的字母直接执行（像 Windows 菜单的助记键）。
 *
 * 菜单文字是中文，Radix 自带的「按首字母跳转」匹配不上，所以给每项挂一个 `data-menu-accel`，
 * 菜单内容的 keydown 里按键找到对应项：普通项 click（走 Radix 的 onSelect 并关菜单），
 * 子菜单入口 focus + ArrowRight（打开子菜单并聚焦第一项）。禁用项不响应。
 *
 * 只处理焦点在本层菜单里的按键：子菜单（portal 出去的）里的按键在 React 树上也会冒泡到这里，要跳过。
 */
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { ContextMenuShortcut } from "@/components/ui/context-menu";

export const MENU_ACCEL_ATTR = "data-menu-accel";
/** 删除类菜单项用 Delete / Backspace */
export const DELETE_ACCEL = "delete";

/** 挂到 ContextMenuItem / ContextMenuSubTrigger 上的属性。 */
export function accel(key: string): Record<string, string> {
  const normalized = key.toLowerCase();
  return {
    [MENU_ACCEL_ATTR]: normalized,
    "aria-keyshortcuts": normalized === DELETE_ACCEL ? "Delete" : normalized.toUpperCase(),
  };
}

/** 菜单项右侧显示的按键提示（读屏走 aria-keyshortcuts，提示本身不进可访问名称）。 */
export function AccelHint({ k }: { k: string }) {
  const label = k === DELETE_ACCEL ? "Del" : k.toUpperCase();
  return <ContextMenuShortcut aria-hidden="true">{label}</ContextMenuShortcut>;
}

function accelKeyOf(event: ReactKeyboardEvent<HTMLElement>): string | null {
  if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return null;
  if (event.nativeEvent.isComposing) return null;
  if (event.key === "Delete" || event.key === "Backspace") return DELETE_ACCEL;
  if (event.key.length !== 1) return null;
  const key = event.key.toLowerCase();
  return /^[a-z0-9]$/.test(key) ? key : null;
}

/** 放到 ContextMenuContent 的 onKeyDown 上。 */
export function onMenuAccelKeyDown(event: ReactKeyboardEvent<HTMLElement>): void {
  const root = event.currentTarget;
  if (!(event.target instanceof Node) || !root.contains(event.target)) return;
  const key = accelKeyOf(event);
  if (!key) return;
  const match = Array.from(root.querySelectorAll<HTMLElement>(`[${MENU_ACCEL_ATTR}]`)).find(
    (element) => element.getAttribute(MENU_ACCEL_ATTR) === key,
  );
  if (!match) return;
  // 吃掉按键：不让 Radix 的首字母跳转再处理一次
  event.preventDefault();
  event.stopPropagation();
  if (match.hasAttribute("data-disabled") || match.getAttribute("aria-disabled") === "true") return;
  if (match.getAttribute("aria-haspopup") === "menu") {
    match.focus();
    match.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    return;
  }
  match.click();
}
