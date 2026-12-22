// xterm 私有 API 的唯一落点（升级 xterm 时只需复核本文件 + terminalSnapshotModes.ts）。
// 应用层经 TerminalEngine.getCellSize() / remeasureCellSize() 间接使用，不直接碰 _core。
import type { Terminal } from "@xterm/xterm";
import type { TerminalCellSize } from "../types";

interface CharSizeInternals {
  _core?: { _charSizeService?: { measure?: () => void } };
}

/**
 * 用当前已加载的字体重新量一次单元格。量到新尺寸时 xterm 自己会通知渲染器。
 *
 * xterm 的 CharSizeService 只在 fontFamily / fontSize 选项变化或 DPR 变化时重测；
 * 字体晚到（启动等待 1.5s 超时）时必须手动重量，否则格宽停在回退字体上。
 */
export function remeasureXtermCharSize(term: Terminal): boolean {
  const service = (term as unknown as CharSizeInternals)._core?._charSizeService;
  if (typeof service?.measure !== "function") return false;
  try {
    service.measure();
    return true;
  } catch {
    return false;
  }
}

interface RenderDimensionsInternals {
  _core?: { _renderService?: { dimensions?: { css?: { cell?: TerminalCellSize } } } };
}

/** xterm 当前字号下的单元格 CSS 尺寸（私有 API，与 FitAddon 同源）；不可用返回 null。 */
export function readXtermCellSize(term: Terminal): TerminalCellSize | null {
  const cell = (term as unknown as RenderDimensionsInternals)._core?._renderService?.dimensions?.css?.cell;
  if (!cell || !(cell.width > 0) || !(cell.height > 0)) return null;
  return { width: cell.width, height: cell.height };
}
