/**
 * 画布视图持久化（旧版单画布存档 v1）：卡片位置、相机、详情面板位置。现在的多画布存档见 canvasBook.ts，
 * 这里的解析仍用于从旧存档迁移。从 canvasLayout.ts 拆出（行数），经它原样转出。
 */
import type { XY } from "./canvasLayout";

export interface Viewport {
  x: number;
  y: number;
  zoom: number;
}

export interface PanelRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface CanvasPersisted {
  version: 1;
  positions: Record<string, XY>;
  viewport: Viewport | null;
  panel: PanelRect | null;
}

export const CANVAS_STORAGE_KEY = "cc-panes:workbench-canvas";

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function isXY(value: unknown): value is XY {
  return (
    typeof value === "object" &&
    value !== null &&
    isFiniteNumber((value as XY).x) &&
    isFiniteNumber((value as XY).y)
  );
}

export function emptyCanvas(): CanvasPersisted {
  return { version: 1, positions: {}, viewport: null, panel: null };
}

/** 解析本地存档；任何字段坏了都按缺省处理，不抛。 */
export function parseCanvas(raw: string | null): CanvasPersisted {
  if (!raw) return emptyCanvas();
  try {
    const value = JSON.parse(raw) as Partial<CanvasPersisted>;
    const positions: Record<string, XY> = {};
    for (const [id, at] of Object.entries(value.positions ?? {})) {
      if (isXY(at)) positions[id] = { x: at.x, y: at.y };
    }
    const viewport =
      value.viewport && isXY(value.viewport) && isFiniteNumber(value.viewport.zoom) && value.viewport.zoom > 0
        ? { x: value.viewport.x, y: value.viewport.y, zoom: value.viewport.zoom }
        : null;
    const panel =
      value.panel &&
      isXY(value.panel) &&
      isFiniteNumber(value.panel.width) &&
      isFiniteNumber(value.panel.height)
        ? { ...value.panel }
        : null;
    return { version: 1, positions, viewport, panel };
  } catch {
    return emptyCanvas();
  }
}

export function loadCanvas(storage: Pick<Storage, "getItem"> = localStorage): CanvasPersisted {
  try {
    return parseCanvas(storage.getItem(CANVAS_STORAGE_KEY));
  } catch {
    return emptyCanvas();
  }
}

export function saveCanvas(state: CanvasPersisted, storage: Pick<Storage, "setItem"> = localStorage): void {
  try {
    storage.setItem(CANVAS_STORAGE_KEY, JSON.stringify(state));
  } catch {
    // 存储满 / 隐私模式：视图不持久化不影响功能
  }
}

/** 丢掉已经不存在的任务的位置，防止存档无限增长。 */
export function prunePositions(
  positions: Readonly<Record<string, XY>>,
  liveIds: ReadonlySet<string>,
): Record<string, XY> {
  const out: Record<string, XY> = {};
  for (const [id, at] of Object.entries(positions)) {
    if (liveIds.has(id)) out[id] = at;
  }
  return out;
}
