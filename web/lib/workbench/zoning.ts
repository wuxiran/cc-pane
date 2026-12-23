/**
 * 画布自动分区按什么分：默认按工作空间（`zoneKeyOf`），也可以按布局。
 * 按布局要读窗格数据，这里只留一个可注入的解析器，纯排布函数（groupZones / tidy / placeMissing）不依赖 store；
 * 解析器由 `components/workbench/canvas/layoutZoning.ts` 装上。
 */
import type { TaskThread } from "@/types/workbench";
import { zoneKeyOf, zoneLabelOf } from "./threads";

/** 与 CanvasBook.zoneBy 同一组取值（书里存它） */
export type ZoneBy = "workspace" | "layout";

/** 区域类别：工作空间 / 布局 / 按布局分时不在任何布局里的卡 */
export type ZoneKind = "workspace" | "layout" | "none";

export interface ZoneRef {
  key: string;
  label: string;
  kind: ZoneKind;
}

export type ZoneResolver = (thread: TaskThread) => ZoneRef | null;

let resolver: ZoneResolver | null = null;

export function setZoneResolver(next: ZoneResolver | null): void {
  resolver = next;
}

export function workspaceZoneOf(thread: TaskThread): ZoneRef {
  return { key: zoneKeyOf(thread), label: zoneLabelOf(thread), kind: "workspace" };
}

/** 这张卡归哪个区域；解析器返回 null 时按工作空间。 */
export function zoneOf(thread: TaskThread): ZoneRef {
  return resolver?.(thread) ?? workspaceZoneOf(thread);
}
