// 方块元素（U+2580–259F，不含 2591–2593 的灰度块）按几何形状画满字格。
// 字体里的方块字形通常比字格矮一点，拼成的图标上下行之间会露出缝；xterm 的 WebGL 渲染器也是自己画。
import type { GhosttyCell } from "ghostty-web";

const FLAG_INVERSE = 16;
const FLAG_INVISIBLE = 32;
const FLAG_FAINT = 128;
const DECORATIONS = 4 | 8;

type Rect = readonly [x: number, y: number, width: number, height: number];

const TOP_LEFT: Rect = [0, 0, 4, 4];
const TOP_RIGHT: Rect = [4, 0, 4, 4];
const BOTTOM_LEFT: Rect = [0, 4, 4, 4];
const BOTTOM_RIGHT: Rect = [4, 4, 4, 4];

const QUADRANTS: Readonly<Record<number, readonly Rect[]>> = {
  0x2596: [BOTTOM_LEFT],
  0x2597: [BOTTOM_RIGHT],
  0x2598: [TOP_LEFT],
  0x2599: [TOP_LEFT, BOTTOM_LEFT, BOTTOM_RIGHT],
  0x259a: [TOP_LEFT, BOTTOM_RIGHT],
  0x259b: [TOP_LEFT, TOP_RIGHT, BOTTOM_LEFT],
  0x259c: [TOP_LEFT, TOP_RIGHT, BOTTOM_RIGHT],
  0x259d: [TOP_RIGHT],
  0x259e: [TOP_RIGHT, BOTTOM_LEFT],
  0x259f: [TOP_RIGHT, BOTTOM_LEFT, BOTTOM_RIGHT],
};

/** 以八分之一字格为单位的矩形；不是方块元素返回 null。 */
export function blockGlyphRects(codepoint: number): readonly Rect[] | null {
  if (codepoint < 0x2580 || codepoint > 0x259f) return null;
  if (codepoint === 0x2580) return [[0, 0, 8, 4]];
  if (codepoint <= 0x2588) {
    const eighths = codepoint - 0x2580;
    return [[0, 8 - eighths, 8, eighths]];
  }
  if (codepoint <= 0x258f) return [[0, 0, 0x2590 - codepoint, 8]];
  if (codepoint === 0x2590) return [[4, 0, 4, 8]];
  if (codepoint === 0x2594) return [[0, 0, 8, 1]];
  if (codepoint === 0x2595) return [[7, 0, 1, 8]];
  return QUADRANTS[codepoint] ?? null;
}

interface BlockGlyphRenderer {
  ctx: CanvasRenderingContext2D;
  metrics: { width: number; height: number };
  devicePixelRatio: number;
  theme: { selectionForeground?: string };
  hoveredLinkRange?: unknown;
  rgbToCSS(r: number, g: number, b: number): string;
  isInSelection(col: number, row: number): boolean;
  renderCellText(cell: GhosttyCell, col: number, row: number): void;
}

export function installBlockGlyphs(target: object): void {
  const renderer = target as BlockGlyphRenderer;
  const fallback = renderer.renderCellText.bind(renderer);
  renderer.renderCellText = (cell, col, row) => {
    const rects = cell.grapheme_len > 0 ? null : blockGlyphRects(cell.codepoint);
    if (!rects || cell.hyperlink_id !== 0 || renderer.hoveredLinkRange || cell.flags & (DECORATIONS | FLAG_INVISIBLE)) {
      fallback(cell, col, row);
      return;
    }
    const { ctx, metrics, devicePixelRatio: dpr } = renderer;
    const inverse = (cell.flags & FLAG_INVERSE) !== 0;
    const color = inverse
      ? renderer.rgbToCSS(cell.bg_r, cell.bg_g, cell.bg_b)
      : renderer.rgbToCSS(cell.fg_r, cell.fg_g, cell.fg_b);
    const selected = renderer.isInSelection(col, row) ? renderer.theme.selectionForeground : undefined;
    ctx.fillStyle = selected ?? color;
    if (cell.flags & FLAG_FAINT) ctx.globalAlpha = 0.5;
    const snap = (value: number) => Math.round(value * dpr) / dpr;
    for (const [x, y, width, height] of rects) {
      const left = snap((col + x / 8) * metrics.width);
      const top = snap((row + y / 8) * metrics.height);
      const right = snap((col + (x + width) / 8) * metrics.width);
      const bottom = snap((row + (y + height) / 8) * metrics.height);
      ctx.fillRect(left, top, right - left, bottom - top);
    }
    if (cell.flags & FLAG_FAINT) ctx.globalAlpha = 1;
  };
}
