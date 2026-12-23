/**
 * 画布搜索：一次算出命中的卡片、自动区域（工作空间 / 布局）和手动区域框，画布上给命中的加彩色框。
 *
 * - 卡片：标题、目标、项目、工作空间、最近提问（同 `matchesSearch`）；
 * - 区域：按区域名（工作空间名 / 布局名 / 手动框名）匹配；
 * - 区域命中时，区域里的卡也算命中（不变暗）——搜布局名时卡片自己的文字里不一定有它。
 */
import { groupZones } from "./canvasLayout";
import type { CanvasSheet } from "./canvasBook";
import { matchesSearch } from "./threads";
import type { TaskThread } from "@/types/workbench";

export interface CanvasSearchResult {
  /** 命中的卡（含命中区域里的卡） */
  cards: ReadonlySet<string>;
  /** 卡片本身的文字命中（加彩色框；只因所在区域命中的卡不加框，只是不变暗） */
  directCards: ReadonlySet<string>;
  /** 命中的自动区域 key（groupZones 的 key） */
  zones: ReadonlySet<string>;
  /** 命中的手动区域框 id */
  frames: ReadonlySet<string>;
}

export function canvasSearchTotal(result: CanvasSearchResult): number {
  return result.directCards.size + result.zones.size + result.frames.size;
}

/** 空查询返回 null（= 没在搜索）。 */
export function searchCanvas(
  threads: readonly TaskThread[],
  sheet: Pick<CanvasSheet, "zones" | "bindings">,
  query: string,
): CanvasSearchResult | null {
  const needle = query.trim().toLowerCase();
  if (!needle) return null;
  const hit = (text: string | null | undefined) => Boolean(text) && text!.toLowerCase().includes(needle);

  const directCards = new Set(threads.filter((thread) => matchesSearch(thread, needle)).map((thread) => thread.id));
  const cards = new Set(directCards);

  const zones = new Set<string>();
  for (const zone of groupZones(threads)) {
    if (zone.kind === "none" || !hit(zone.label)) continue;
    zones.add(zone.key);
    for (const id of zone.taskIds) cards.add(id);
  }

  const frames = new Set<string>();
  for (const zone of sheet.zones) {
    if (!hit(zone.name)) continue;
    frames.add(zone.id);
    for (const thread of threads) {
      if (sheet.bindings[thread.id] === zone.id) cards.add(thread.id);
    }
  }

  return { cards, directCards, zones, frames };
}
