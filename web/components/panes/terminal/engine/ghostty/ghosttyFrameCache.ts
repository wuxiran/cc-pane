// ghostty-web 0.4.0 渲染器的两处补丁：
//   1. getLine(row) 每次都把整个视口从 WASM 重新解码一遍再拷贝该行，整屏重绘是
//      行数² 的开销。这里让一帧内只解码一次视口，各行直接取切片（渲染期间只读）。
//   2. 空白格也逐个 fillText(" ")；没有下划线 / 删除线时画了也看不见，跳过。
// 只在 renderer.render() 执行期间替换 getLine，其他调用方行为不变。
import type { GhosttyCell } from "ghostty-web";

const FLAG_UNDERLINE = 4;
const FLAG_STRIKETHROUGH = 8;

interface FrameBuffer {
  getLine(row: number): GhosttyCell[] | null;
  getDimensions(): { cols: number; rows: number };
  update?(): unknown;
  getViewport?(): GhosttyCell[];
}

interface PatchableRenderer {
  render(buffer: FrameBuffer, ...rest: unknown[]): void;
  renderCellText?(cell: GhosttyCell, col: number, row: number): void;
  hoveredLinkRange?: unknown;
}

export function installFrameCache(target: object): void {
  const renderer = target as PatchableRenderer;
  const render = renderer.render.bind(renderer);
  renderer.render = (buffer, ...rest) => {
    const { update, getViewport } = buffer;
    if (typeof update !== "function" || typeof getViewport !== "function") {
      render(buffer, ...rest);
      return;
    }
    const { cols, rows } = buffer.getDimensions();
    const hadOwn = Object.prototype.hasOwnProperty.call(buffer, "getLine");
    const original = buffer.getLine;
    let cells: GhosttyCell[] | null = null;
    buffer.getLine = (row) => {
      if (row < 0 || row >= rows) return null;
      if (!cells) {
        update.call(buffer);
        cells = getViewport.call(buffer);
      }
      return cells.slice(row * cols, (row + 1) * cols);
    };
    try {
      render(buffer, ...rest);
    } finally {
      if (hadOwn) buffer.getLine = original;
      else delete (buffer as Partial<FrameBuffer>).getLine;
    }
  };

  const renderCellText = renderer.renderCellText?.bind(renderer);
  if (renderCellText) {
    renderer.renderCellText = (cell, col, row) => {
      if (isInvisibleBlank(cell) && !renderer.hoveredLinkRange) return;
      renderCellText(cell, col, row);
    };
  }
}

function isInvisibleBlank(cell: GhosttyCell): boolean {
  return (
    (cell.codepoint === 32 || cell.codepoint === 0) &&
    cell.grapheme_len === 0 &&
    cell.hyperlink_id === 0 &&
    (cell.flags & (FLAG_UNDERLINE | FLAG_STRIKETHROUGH)) === 0
  );
}
