/**
 * Copyright (c) 2019 The xterm.js authors. All rights reserved.
 * Portions copyright (c) 2026 Lovecast Inc. (stablyai/orca)
 * @license MIT（全文见同目录 LICENSE）
 *
 * SerializeAddon 的单元格辅助函数，来历与 PATCH 编号见 SerializeAddon.ts。
 */

import type { IBufferCell, IBufferLine, Terminal } from '@xterm/xterm';

/** xterm 内部 AttributeData 中这里用到的部分：有样式、没有字符内容。 */
export type IAttributeData = Omit<IBufferCell, 'getWidth' | 'getChars' | 'getCode'>;

interface TerminalInternals {
  _core: {
    _inputHandler: { _curAttrData: IAttributeData };
    _oscLinkService?: { getLinkData(linkId: number): { id?: string; uri: string } | undefined };
  };
}

export function internals(terminal: Terminal): TerminalInternals['_core'] {
  return (terminal as unknown as TerminalInternals)._core;
}

// PATCH 2: 公开 API 不暴露单元格的链接 id，只能读内部字段。单元格对象是复用的，没有扩展属性的
// 格子不会清掉上一格留下的 `extended`，必须先看 hasExtendedAttrs，否则链接会漏到后面的文字上。
export function getOscLinkId(cell: IBufferCell | IAttributeData): number {
  const { extended, hasExtendedAttrs } = cell as {
    extended?: { urlId?: number };
    hasExtendedAttrs?(): number;
  };
  return hasExtendedAttrs?.call(cell) ? (extended?.urlId ?? 0) : 0;
}

export function getOscLinkOpenSequence(terminal: Terminal, linkId: number): string {
  const data = linkId ? internals(terminal)._oscLinkService?.getLinkData(linkId) : undefined;
  if (!data) {
    return '';
  }
  return `\u001b]8;${data.id === undefined ? '' : `id=${data.id}`};${data.uri}\u001b\\`;
}

// PATCH 3: 宽字符的后半格落在屏幕外时，重放到最后一列会折行，改成一个空格子。
export function isClippedWideCell(line: IBufferLine, col: number, cols: number, cell: IBufferCell): boolean {
  return col === cols - 1 && line.length > cols && cell.getWidth() > 1;
}

// CellData.content 的布局：宽度 1、没有字符。
const BLANK_CELL_CONTENT = 1 << 22;

export function blankClippedWideCell(cell: IBufferCell): IBufferCell {
  (cell as IBufferCell & { content: number }).content = BLANK_CELL_CONTENT;
  return cell;
}

export function equalFg(cell1: IBufferCell | IAttributeData, cell2: IBufferCell): boolean {
  return cell1.getFgColorMode() === cell2.getFgColorMode()
    && cell1.getFgColor() === cell2.getFgColor();
}

export function equalBg(cell1: IBufferCell | IAttributeData, cell2: IBufferCell): boolean {
  return cell1.getBgColorMode() === cell2.getBgColorMode()
    && cell1.getBgColor() === cell2.getBgColor();
}

export function equalFlags(cell1: IBufferCell | IAttributeData, cell2: IBufferCell): boolean {
  return cell1.isInverse() === cell2.isInverse()
    && cell1.isBold() === cell2.isBold()
    && cell1.isUnderline() === cell2.isUnderline()
    && cell1.isOverline() === cell2.isOverline()
    && cell1.isBlink() === cell2.isBlink()
    && cell1.isInvisible() === cell2.isInvisible()
    && cell1.isItalic() === cell2.isItalic()
    && cell1.isDim() === cell2.isDim()
    && cell1.isStrikethrough() === cell2.isStrikethrough();
}
