// cell 网格 → ANSI 快照：把回滚 + 视口按 cell 颜色 / 属性重新编码成 VT 字节流，
// 写回一个新终端（任意引擎）即可还原画面。用途对应 xterm SerializeAddon：休眠恢复、
// checkpoint 上传。只依赖 ghosttyGrid 的 GridSource，daemon 侧屏幕模型同样适用。
//
// 已知取舍：
//   - libghostty-vt 的 cell 颜色是解析后的 RGB，没有「默认色」标记。与终端默认前景 /
//     背景相同的颜色按默认色（SGR 39 / 49）输出，换主题后恢复内容仍跟随新主题；
//     恰好显式设成同色的文本会被当成默认色，可接受。
//   - 回滚区 API 不暴露软换行标记，回滚按物理行硬换行输出；视口内的软换行保留。
//   - 终端模式（鼠标跟踪、bracketed paste、应用光标键等）不在快照里，由应用在恢复后重新协商。
import { GRID_CELL_FLAGS, type GridCell, type GridSource } from "./ghosttyGrid";

export interface AnsiSnapshotColors {
  foreground: number;
  background: number;
}

export interface AnsiSnapshotOptions {
  scrollbackLimit?: number;
  /** 终端默认前景 / 背景（0xRRGGBB）；缺省时颜色一律显式输出。 */
  defaults?: AnsiSnapshotColors;
}

interface Style {
  fg: number | null;
  bg: number | null;
  flags: number;
}

const DEFAULT_STYLE: Style = { fg: null, bg: null, flags: 0 };
const STYLED_FLAGS =
  GRID_CELL_FLAGS.bold |
  GRID_CELL_FLAGS.italic |
  GRID_CELL_FLAGS.underline |
  GRID_CELL_FLAGS.strikethrough |
  GRID_CELL_FLAGS.inverse |
  GRID_CELL_FLAGS.invisible |
  GRID_CELL_FLAGS.blink |
  GRID_CELL_FLAGS.faint;

function packRgb(r: number, g: number, b: number): number {
  return (r << 16) | (g << 8) | b;
}

function cellStyle(cell: GridCell, defaults?: AnsiSnapshotColors): Style {
  const fg = packRgb(cell.fg_r, cell.fg_g, cell.fg_b);
  const bg = packRgb(cell.bg_r, cell.bg_g, cell.bg_b);
  return {
    fg: defaults && fg === defaults.foreground ? null : fg,
    bg: defaults && bg === defaults.background ? null : bg,
    flags: cell.flags & STYLED_FLAGS,
  };
}

function sameStyle(a: Style, b: Style): boolean {
  return a.fg === b.fg && a.bg === b.bg && a.flags === b.flags;
}

function colorParams(base: 38 | 48, color: number | null): string {
  if (color === null) return base === 38 ? "39" : "49";
  return `${base};2;${(color >> 16) & 0xff};${(color >> 8) & 0xff};${color & 0xff}`;
}

/** 从默认状态切到目标样式的 SGR（总是先 0 复位，简单且无状态泄漏）。 */
export function sgrFor(style: Style): string {
  if (sameStyle(style, DEFAULT_STYLE)) return "\x1b[0m";
  const params = ["0"];
  const flag = (mask: number, code: string) => {
    if (style.flags & mask) params.push(code);
  };
  flag(GRID_CELL_FLAGS.bold, "1");
  flag(GRID_CELL_FLAGS.faint, "2");
  flag(GRID_CELL_FLAGS.italic, "3");
  flag(GRID_CELL_FLAGS.underline, "4");
  flag(GRID_CELL_FLAGS.blink, "5");
  flag(GRID_CELL_FLAGS.inverse, "7");
  flag(GRID_CELL_FLAGS.invisible, "8");
  flag(GRID_CELL_FLAGS.strikethrough, "9");
  if (style.fg !== null) params.push(colorParams(38, style.fg));
  if (style.bg !== null) params.push(colorParams(48, style.bg));
  return `\x1b[${params.join(";")}m`;
}

/** 一行 cell → 带 SGR 的文本（去掉行尾的默认样式空白）。 */
export function encodeRow(
  cells: readonly GridCell[],
  start: number,
  cols: number,
  grapheme: (col: number) => string,
  defaults?: AnsiSnapshotColors,
  trimRight = true,
): string {
  let end = cols;
  while (trimRight && end > 0) {
    const cell = cells[start + end - 1];
    if (!cell) {
      end--;
      continue;
    }
    const blank = cell.codepoint === 0 || cell.codepoint === 32;
    if (!blank || !sameStyle(cellStyle(cell, defaults), DEFAULT_STYLE)) break;
    end--;
  }
  let out = "";
  let current = DEFAULT_STYLE;
  for (let col = 0; col < end; col++) {
    const cell = cells[start + col];
    if (!cell || cell.width === 0) continue;
    const style = cellStyle(cell, defaults);
    if (!sameStyle(style, current)) {
      out += sgrFor(style);
      current = style;
    }
    if (cell.grapheme_len > 0) out += grapheme(col);
    else out += cell.codepoint === 0 ? " " : String.fromCodePoint(cell.codepoint);
  }
  if (!sameStyle(current, DEFAULT_STYLE)) out += "\x1b[0m";
  return out;
}

interface RgbLike {
  r: number;
  g: number;
  b: number;
}

/** 从 ghostty-web getColors() 的结果取默认前景 / 背景。 */
export function defaultsFromColors(colors: { foreground: RgbLike; background: RgbLike }): AnsiSnapshotColors {
  return {
    foreground: packRgb(colors.foreground.r, colors.foreground.g, colors.foreground.b),
    background: packRgb(colors.background.r, colors.background.g, colors.background.b),
  };
}

/** 生成完整快照：回滚 → 视口 → 光标定位（备用屏时先切入备用屏再画视口）。 */
export function serializeGridToAnsi(source: GridSource, options: AnsiSnapshotOptions = {}): string {
  const { defaults } = options;
  const parts: string[] = [];
  const total = source.getScrollbackLength();
  const first = Math.max(0, total - (options.scrollbackLimit ?? Infinity));
  const alternate = source.isAlternateScreen();
  // 备用屏没有回滚；主屏的回滚此时不可见，跳过以免恢复后被备用屏盖住时错位。
  if (!alternate) {
    for (let offset = first; offset < total; offset++) {
      const cells = source.getScrollbackLine(offset) ?? [];
      parts.push(
        `${encodeRow(cells, 0, cells.length, (col) => source.getScrollbackGraphemeString(offset, col), defaults)}\r\n`,
      );
    }
  } else {
    parts.push("\x1b[?1049h\x1b[H\x1b[2J");
  }
  source.update();
  const viewport = source.getViewport();
  for (let row = 0; row < source.rows; row++) {
    // 软换行行必须原样写满整行（不裁尾空白）让终端自动折行，也不能再补 CRLF。
    // isRowWrapped(r) = 第 r 行是上一行的软换行续行（xterm isWrapped 口径），故看下一行。
    const wrapped = row + 1 < source.rows && source.isRowWrapped(row + 1);
    const grapheme = (col: number) => source.getGraphemeString(row, col);
    const text = encodeRow(viewport, row * source.cols, source.cols, grapheme, defaults, !wrapped);
    const last = row === source.rows - 1;
    parts.push(last || wrapped ? text : `${text}\r\n`);
  }
  const cursor = source.getCursor();
  parts.push(`\x1b[${cursor.y + 1};${cursor.x + 1}H`);
  if (!cursor.visible) parts.push("\x1b[?25l");
  return parts.join("");
}

/**
 * 需要随快照恢复的 DEC 私有模式（与 xterm SerializeAddon + terminalSnapshotModes 覆盖面对齐）：
 * 应用光标键、自动换行、鼠标跟踪 / 编码、焦点上报、bracketed paste。只输出与默认值不同的。
 */
const SNAPSHOT_DEC_MODES: { mode: number; defaultOn: boolean }[] = [
  { mode: 1, defaultOn: false },
  { mode: 7, defaultOn: true },
  { mode: 1000, defaultOn: false },
  { mode: 1002, defaultOn: false },
  { mode: 1003, defaultOn: false },
  { mode: 1004, defaultOn: false },
  { mode: 1006, defaultOn: false },
  { mode: 1016, defaultOn: false },
  { mode: 2004, defaultOn: false },
];

export function serializeDecModes(getMode: (mode: number) => boolean): string {
  let out = "";
  for (const { mode, defaultOn } of SNAPSHOT_DEC_MODES) {
    const on = getMode(mode);
    if (on !== defaultOn) out += `\x1b[?${mode}${on ? "h" : "l"}`;
  }
  return out;
}
