import { GAP_X, GAP_Y, type XY } from "./canvasLayout";
import { DEFAULT_SIZE, type SizeOf } from "./canvasBook";

export type ArrangeMode = "row" | "column" | "grid";

/** 排成行 / 列 / 网格：从选区左上角开始，按原来的先后顺序排。 */
export function arrange(
  positions: Readonly<Record<string, XY>>,
  taskIds: readonly string[],
  mode: ArrangeMode,
  sizeOf: SizeOf = DEFAULT_SIZE,
): Record<string, XY> {
  const items = taskIds
    .filter((id) => positions[id])
    .map((id) => ({ id, at: positions[id], size: sizeOf(id) }))
    .sort((a, b) => (mode === "column" ? a.at.y - b.at.y || a.at.x - b.at.x : a.at.x - b.at.x || a.at.y - b.at.y));
  if (items.length === 0) return { ...positions };
  const originX = Math.min(...items.map((item) => item.at.x));
  const originY = Math.min(...items.map((item) => item.at.y));
  const columns = mode === "row" ? items.length : mode === "column" ? 1 : Math.ceil(Math.sqrt(items.length));
  const cellW = Math.max(...items.map((item) => item.size.width)) + GAP_X;
  const cellH = Math.max(...items.map((item) => item.size.height)) + GAP_Y;
  const out = { ...positions };
  items.forEach((item, index) => {
    out[item.id] = { x: originX + (index % columns) * cellW, y: originY + Math.floor(index / columns) * cellH };
  });
  return out;
}

