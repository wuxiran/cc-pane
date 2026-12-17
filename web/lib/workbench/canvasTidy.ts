/** 画布整理（手动「整理」与自动整理共用）。纯函数。 */
import type { TaskThread } from "@/types/workbench";
import type { CanvasSheet } from "./canvasBook";
import { tidyLayout, ZONE_GAP } from "./canvasLayout";

/**
 * 整理一张画布：只动没绑定到手动区域框的卡（绑定的跟着自己的框），整理结果放在所有区域框右边，不压到框上。
 * 位置没变时原样返回同一个对象（调用方据此跳过保存）。
 */
export function tidySheet(sheet: CanvasSheet, threads: readonly TaskThread[], aspect?: number): CanvasSheet {
  const free = threads.filter((thread) => !sheet.bindings[thread.id]);
  const laid = tidyLayout(free, { aspect });
  const right = sheet.zones.length > 0 ? Math.max(...sheet.zones.map((zone) => zone.x + zone.width)) + ZONE_GAP : 0;
  const positions = { ...sheet.positions };
  let changed = false;
  for (const [id, at] of Object.entries(laid)) {
    const next = { x: at.x + right, y: at.y };
    const prev = positions[id];
    if (!prev || prev.x !== next.x || prev.y !== next.y) changed = true;
    positions[id] = next;
  }
  return changed ? { ...sheet, positions } : sheet;
}
