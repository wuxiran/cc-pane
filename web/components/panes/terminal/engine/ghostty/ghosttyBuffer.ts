// TerminalBufferNamespace 的 ghostty 实现：把 libghostty-vt 的「回滚 + 活动屏」拼成
// xterm 口径的一块缓冲（行号 0 = 最旧回滚行，baseY = 活动屏第一行，viewportY = 当前
// 可见首行）。读路径按写入代次缓存视口 cell，避免逐行读时每次都跨 WASM 拷整屏。
import type {
  TerminalBuffer,
  TerminalBufferCell,
  TerminalBufferLine,
  TerminalBufferNamespace,
} from "../types";
import type { GridCell, GridSource } from "./ghosttyGrid";
import { cellsToText } from "./ghosttyGrid";

export interface GhosttyBufferHost {
  /** open 之前为 null。 */
  grid(): GridSource | null;
  /** ghostty-web 的滚动偏移：0 = 底部，N = 向上滚了 N 行（可能是小数，平滑滚动中）。 */
  scrollOffset(): number;
  /** 写入 / resize / reset 时递增，用作缓存失效键。 */
  generation(): number;
}

class GhosttyCell implements TerminalBufferCell {
  constructor(
    private chars = "",
    private width = 1,
  ) {}
  set(chars: string, width: number): this {
    this.chars = chars;
    this.width = width;
    return this;
  }
  getChars(): string {
    return this.chars;
  }
  getWidth(): number {
    return this.width;
  }
}

class GhosttyLine implements TerminalBufferLine {
  constructor(
    private readonly cells: readonly GridCell[],
    private readonly start: number,
    readonly length: number,
    readonly isWrapped: boolean,
    private readonly grapheme: (col: number) => string,
  ) {}

  translateToString(trimRight = false, startColumn = 0, endColumn = this.length): string {
    const from = Math.max(0, startColumn);
    const to = Math.min(this.length, endColumn);
    if (to <= from) return "";
    return cellsToText(this.cells, this.start + from, to - from, (col) => this.grapheme(col + from), trimRight);
  }

  getCell(x: number, cell?: TerminalBufferCell): TerminalBufferCell | undefined {
    if (x < 0 || x >= this.length) return undefined;
    const raw = this.cells[this.start + x];
    if (!raw) return undefined;
    const chars =
      raw.width === 0
        ? ""
        : raw.grapheme_len > 0
          ? this.grapheme(x)
          : raw.codepoint === 0
            ? ""
            : String.fromCodePoint(raw.codepoint);
    const target = cell instanceof GhosttyCell ? cell : new GhosttyCell();
    return target.set(chars, raw.width);
  }
}

class GhosttyActiveBuffer implements TerminalBuffer {
  private cacheGeneration = -1;
  private cachedViewport: GridCell[] = [];

  constructor(private readonly host: GhosttyBufferHost) {}

  private get source(): GridSource | null {
    return this.host.grid();
  }

  private get scrollbackLength(): number {
    const grid = this.source;
    if (!grid || grid.isAlternateScreen()) return 0;
    return grid.getScrollbackLength();
  }

  get type(): "normal" | "alternate" {
    return this.source?.isAlternateScreen() ? "alternate" : "normal";
  }

  get cursorX(): number {
    return this.source?.getCursor().x ?? 0;
  }

  get cursorY(): number {
    return this.source?.getCursor().y ?? 0;
  }

  get baseY(): number {
    return this.scrollbackLength;
  }

  get viewportY(): number {
    const base = this.baseY;
    return Math.max(0, Math.min(base, base - Math.floor(this.host.scrollOffset())));
  }

  get length(): number {
    return this.scrollbackLength + (this.source?.rows ?? 0);
  }

  private viewportCells(grid: GridSource): GridCell[] {
    const generation = this.host.generation();
    if (generation !== this.cacheGeneration) {
      grid.update();
      // getViewport 返回复用池：拷一份浅副本，避免下次读时被覆盖。
      this.cachedViewport = grid.getViewport().map((cell) => ({ ...cell }));
      this.cacheGeneration = generation;
    }
    return this.cachedViewport;
  }

  getLine(y: number): TerminalBufferLine | undefined {
    const grid = this.source;
    if (!grid || y < 0 || y >= this.length) return undefined;
    const scrollback = this.scrollbackLength;
    if (y < scrollback) {
      const cells = grid.getScrollbackLine(y) ?? [];
      // 回滚区 API 不暴露软换行标记：一律按硬换行（isWrapped=false）。
      return new GhosttyLine(cells, 0, cells.length, false, (col) => grid.getScrollbackGraphemeString(y, col));
    }
    const row = y - scrollback;
    const cells = this.viewportCells(grid);
    return new GhosttyLine(cells, row * grid.cols, grid.cols, grid.isRowWrapped(row), (col) =>
      grid.getGraphemeString(row, col),
    );
  }

  getNullCell(): TerminalBufferCell {
    return new GhosttyCell("", 1);
  }
}

export function createGhosttyBufferNamespace(host: GhosttyBufferHost): TerminalBufferNamespace {
  const active = new GhosttyActiveBuffer(host);
  return { active };
}
