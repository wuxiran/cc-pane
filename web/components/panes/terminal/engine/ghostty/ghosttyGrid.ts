// 屏幕网格（cell 级）读取与快照：把 libghostty-vt 的 cell 数组还原成文本行。
//
// 只依赖下面的 GridSource 结构接口，不依赖 ghostty-web 的类——ghostty-web 的
// GhosttyTerminal 天然满足它；未来 daemon 侧 libghostty-vt 屏幕模型经 IPC 下发的
// cell 快照只要套成同一形状，就能复用本模块做文本提取 / 快照比对。

/** 与 ghostty_cell_t 对齐的最小 cell 形状（ghostty-web GhosttyCell 的子集）。 */
export interface GridCell {
  codepoint: number;
  /** 0 = 宽字符右半边的占位格；1 = 普通；2 = 宽字符左半边。 */
  width: number;
  /** >0 表示该格是多码点字素簇，需要经 getGraphemeString 取完整文本。 */
  grapheme_len: number;
  fg_r: number;
  fg_g: number;
  fg_b: number;
  bg_r: number;
  bg_g: number;
  bg_b: number;
  flags: number;
}

export interface GridSource {
  readonly cols: number;
  readonly rows: number;
  /** 同步 render state；读取 viewport 前必须调用。 */
  update(): unknown;
  /** 行优先的 cols*rows 个 cell（实现可复用同一数组，调用方不得长期持有）。 */
  getViewport(): GridCell[];
  getGraphemeString(row: number, col: number): string;
  getScrollbackLength(): number;
  getScrollbackLine(offset: number): GridCell[] | null;
  getScrollbackGraphemeString(offset: number, col: number): string;
  /** 第 row 行是否为上一行的软换行续行（与 xterm IBufferLine.isWrapped 同口径）。 */
  isRowWrapped(row: number): boolean;
  isAlternateScreen(): boolean;
  getCursor(): { x: number; y: number; visible: boolean | number };
}

/** 与 ghostty-web CellFlags 一致的位定义。 */
export const GRID_CELL_FLAGS = {
  bold: 1,
  italic: 2,
  underline: 4,
  strikethrough: 8,
  inverse: 16,
  invisible: 32,
  blink: 64,
  faint: 128,
} as const;

function cellText(cell: GridCell, grapheme: () => string): string {
  if (cell.width === 0) return "";
  if (cell.grapheme_len > 0) return grapheme();
  return cell.codepoint === 0 ? " " : String.fromCodePoint(cell.codepoint);
}

export function cellsToText(
  cells: readonly GridCell[],
  start: number,
  cols: number,
  grapheme: (col: number) => string,
  trimRight = true,
): string {
  let text = "";
  for (let col = 0; col < cols; col++) {
    const cell = cells[start + col];
    if (!cell) break;
    text += cellText(cell, () => grapheme(col));
  }
  return trimRight ? text.replace(/\s+$/u, "") : text;
}

/** 当前视口（活动屏幕）的文本行。 */
export function readViewportLines(source: GridSource, trimRight = true): string[] {
  source.update();
  const cells = source.getViewport();
  const lines: string[] = [];
  for (let row = 0; row < source.rows; row++) {
    lines.push(
      cellsToText(cells, row * source.cols, source.cols, (col) => source.getGraphemeString(row, col), trimRight),
    );
  }
  return lines;
}

/** 回滚区文本行（最旧在前）。limit 限制读取最近的 N 行。 */
export function readScrollbackLines(source: GridSource, limit = Infinity, trimRight = true): string[] {
  const total = source.getScrollbackLength();
  const first = Math.max(0, total - limit);
  const lines: string[] = [];
  for (let offset = first; offset < total; offset++) {
    const cells = source.getScrollbackLine(offset) ?? [];
    lines.push(
      cellsToText(cells, 0, cells.length, (col) => source.getScrollbackGraphemeString(offset, col), trimRight),
    );
  }
  return lines;
}

export interface GridTextSnapshot {
  cols: number;
  rows: number;
  alternateScreen: boolean;
  cursor: { x: number; y: number; visible: boolean };
  scrollback: string[];
  viewport: string[];
}

/** 结构化文本快照（回滚 + 视口 + 光标），用于测试断言与恢复快照比对。 */
export function snapshotGrid(source: GridSource, scrollbackLimit = 1000): GridTextSnapshot {
  const viewport = readViewportLines(source);
  const cursor = source.getCursor();
  return {
    cols: source.cols,
    rows: source.rows,
    alternateScreen: source.isAlternateScreen(),
    cursor: { x: cursor.x, y: cursor.y, visible: Boolean(cursor.visible) },
    scrollback: readScrollbackLines(source, scrollbackLimit),
    viewport,
  };
}

/** 把快照拼成一段文本（去掉尾部空行），便于和 xterm buffer 的文本对比。 */
export function snapshotToText(snapshot: GridTextSnapshot): string {
  const lines = [...snapshot.scrollback, ...snapshot.viewport];
  while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  return lines.join("\n");
}
