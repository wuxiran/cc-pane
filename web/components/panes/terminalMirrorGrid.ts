// 被动镜像视图的「终端原样」布局：网格 = PTY 网格，字号缩放去适配格子。
//
// 镜像（星标页）与主视图共享同一 PTY，但不驱动它的尺寸。CLI 的光标定位重绘是按 PTY 的
// cols×rows 算的；镜像若按自己的容器 fit 出别的网格，重绘就落在错误的列/行上（表格行重叠、
// 状态行重复、底栏出现在正文中间）。所以镜像必须按 PTY 网格渲染：
//   1. term.resize(PTY cols, rows)——只动本地 xterm，绝不写回 PTY；
//   2. 在 [min, base] 内挑能装下整个网格的最大字号（同 iOS TerminalCellMetrics.fittingFontSize）；
//   3. 最小字号仍装不下时允许宿主滚动，而不是重新折行。
import type { FitAddon } from "@xterm/addon-fit";
import type { Terminal } from "@xterm/xterm";
import { getPtyGeometry, subscribePtyGeometry, type PtyGeometry } from "@/services/terminalPtyGeometry";

/** 镜像缩放的字号下限（px）。再小就看不清了，改为允许滚动。 */
export const MIRROR_MIN_FONT_SIZE = 6;
/** 字号搜索步长。xterm 格宽按设备像素取整，半像素步长足够细。 */
export const MIRROR_FONT_STEP = 0.5;
/** xterm 视口滚动条占宽（与 FitAddon 一致：scrollback>0 时预留）。 */
const DEFAULT_SCROLL_BAR_WIDTH = 14;
/** 实测校验时最多再往下调几档（格宽取整误差兜底）。 */
const MAX_VERIFY_STEPS = 6;

export interface CellSize {
  width: number;
  height: number;
}

export interface FittingFontSizeInput {
  cols: number;
  rows: number;
  /** 可用于网格的宽高（已扣除滚动条/内边距）。 */
  width: number;
  height: number;
  maxSize: number;
  minSize: number;
  step?: number;
  /** 给定字号下的单元格 CSS 尺寸。 */
  cellAt: (fontSize: number) => CellSize;
}

/** 从 maxSize 往下找第一个让 cols×rows 网格装进 width×height 的字号；都装不下返回 minSize。 */
export function fittingFontSize({
  cols,
  rows,
  width,
  height,
  maxSize,
  minSize,
  step = MIRROR_FONT_STEP,
  cellAt,
}: FittingFontSizeInput): number {
  if (cols <= 0 || rows <= 0 || !(maxSize > 0)) return maxSize;
  const floor = Math.min(minSize, maxSize);
  for (let size = maxSize; size >= floor; size = roundStep(size - step)) {
    const cell = cellAt(size);
    if (cols * cell.width <= width && rows * cell.height <= height) return size;
  }
  return floor;
}

function roundStep(value: number): number {
  return Math.round(value * 100) / 100;
}

/** 按已测得的单元格线性推算任意字号下的单元格（等宽字体格宽/行高随字号近似线性）。 */
export function linearCellEstimator(measured: CellSize, measuredFontSize: number): (fontSize: number) => CellSize {
  return (fontSize) => ({
    width: (measured.width * fontSize) / measuredFontSize,
    height: (measured.height * fontSize) / measuredFontSize,
  });
}

interface RenderDimensionsInternals {
  _core?: { _renderService?: { dimensions?: { css?: { cell?: CellSize } } } };
}

/** xterm 当前字号下的单元格 CSS 尺寸（私有 API，与 FitAddon 同源）；不可用返回 null。 */
export function readTerminalCellSize(term: Terminal): CellSize | null {
  const cell = (term as unknown as RenderDimensionsInternals)._core?._renderService?.dimensions?.css?.cell;
  if (!cell || !(cell.width > 0) || !(cell.height > 0)) return null;
  return { width: cell.width, height: cell.height };
}

export interface MirrorGridHost {
  clientWidth: number;
  clientHeight: number;
  style: { overflow: string };
}

export interface MirrorGridTerminal {
  cols: number;
  rows: number;
  options: { fontSize?: number; scrollback?: number };
  resize: (cols: number, rows: number) => void;
}

export interface ApplyMirrorGridOptions {
  /** PTY 当前网格；未知时回落为本地 fit（旧行为）。 */
  geometry: PtyGeometry | null;
  /** 镜像字号上限：用户配置/缩放后的字号。 */
  baseFontSize: number;
  minFontSize?: number;
  /** 读当前字号下的单元格尺寸（默认读 xterm 渲染尺寸）。 */
  measureCell?: (term: MirrorGridTerminal) => CellSize | null;
}

export interface MirrorGridResult {
  mode: "pty-grid" | "local-fit";
  cols: number;
  rows: number;
  fontSize: number;
  /** 最小字号仍装不下：宿主改为可滚动。 */
  overflow: boolean;
}

function setFontSize(term: MirrorGridTerminal, fontSize: number): void {
  if (term.options.fontSize !== fontSize) term.options.fontSize = fontSize;
}

/**
 * 被动镜像的布局一步：取代 fitAddon.fit()。只改本地 xterm（尺寸与字号），
 * 从不触碰后端 PTY——调用方的 canResizeBackend 对被动镜像恒为假。
 */
export function applyMirrorGrid(
  term: MirrorGridTerminal,
  fitAddon: Pick<FitAddon, "fit">,
  host: MirrorGridHost,
  { geometry, baseFontSize, minFontSize = MIRROR_MIN_FONT_SIZE, measureCell = (t) => readTerminalCellSize(t as Terminal) }: ApplyMirrorGridOptions,
): MirrorGridResult {
  if (!geometry) {
    setFontSize(term, baseFontSize);
    if (host.style.overflow) host.style.overflow = "";
    fitAddon.fit();
    return { mode: "local-fit", cols: term.cols, rows: term.rows, fontSize: baseFontSize, overflow: false };
  }

  if (term.cols !== geometry.cols || term.rows !== geometry.rows) term.resize(geometry.cols, geometry.rows);

  const scrollbar = (term.options.scrollback ?? 1) === 0 ? 0 : DEFAULT_SCROLL_BAR_WIDTH;
  const width = Math.max(0, host.clientWidth - scrollbar);
  const height = Math.max(0, host.clientHeight);
  const currentSize = term.options.fontSize ?? baseFontSize;
  const measured = measureCell(term);

  let fontSize = currentSize;
  if (measured && width > 0 && height > 0) {
    fontSize = fittingFontSize({
      cols: geometry.cols,
      rows: geometry.rows,
      width,
      height,
      maxSize: baseFontSize,
      minSize: minFontSize,
      cellAt: linearCellEstimator(measured, currentSize),
    });
    setFontSize(term, fontSize);
    // 线性推算之后用实测校验：格宽按设备像素取整，可能比推算大一点。
    for (let i = 0; i < MAX_VERIFY_STEPS && fontSize > minFontSize; i += 1) {
      const actual = measureCell(term);
      if (!actual) break;
      if (geometry.cols * actual.width <= width && geometry.rows * actual.height <= height) break;
      fontSize = Math.max(minFontSize, roundStep(fontSize - MIRROR_FONT_STEP));
      setFontSize(term, fontSize);
    }
  }

  const actual = measureCell(term);
  const overflow = Boolean(actual)
    && (geometry.cols * actual!.width > width + 0.5 || geometry.rows * actual!.height > height + 0.5);
  const nextOverflow = overflow ? "auto" : "";
  if (host.style.overflow !== nextOverflow) host.style.overflow = nextOverflow;

  return { mode: "pty-grid", cols: term.cols, rows: term.rows, fontSize, overflow };
}

/**
 * 被动镜像订阅 PTY 网格变化：只认自己当前会话，且只在仍是被动镜像时触发重排。
 * 返回 unsubscribe。
 */
export function followPtyGeometry(
  getSessionId: () => string | null,
  shouldFollow: () => boolean,
  relayout: (geometry: PtyGeometry) => void,
): () => void {
  return subscribePtyGeometry((sessionId, geometry) => {
    if (!shouldFollow() || sessionId !== getSessionId()) return;
    relayout(geometry);
  });
}

interface RefValue<T> {
  current: T;
}

/**
 * 给布局调度器的 getFitAddon：被动镜像时返回一个「fit = 按 PTY 网格 + 缩放字号」的替身，
 * 其 proposeDimensions 恒为 undefined——调度器里所有拿容器提议尺寸去比的分支
 * （退化尺寸拦截、未变跳过、fit 后复核）因此自然失效，网格不再被容器拉回去。
 * 后端 resize 仍由 canResizeBackend 把关：被动镜像恒为假，严格不写 PTY。
 * 非被动（主视图、画布镜像）原样返回真 FitAddon，行为不变。
 */
export function mirrorAwareFitAddon(
  fitAddonRef: RefValue<FitAddon | null>,
  hostRef: RefValue<HTMLElement | null>,
  sessionIdRef: RefValue<string | null>,
  baseFontSizeRef: RefValue<number>,
  isPassiveMirror: () => boolean,
  getTerminal: () => Terminal | null,
  log?: (event: string, payload?: Record<string, unknown>) => void,
): () => FitAddon | null {
  return () => {
    const fitAddon = fitAddonRef.current;
    if (!fitAddon || !isPassiveMirror()) return fitAddon;
    return {
      fit: () => {
        const term = getTerminal();
        const host = hostRef.current;
        if (!term || !host) return;
        const result = applyMirrorGrid(term, fitAddon, host, {
          geometry: getPtyGeometry(sessionIdRef.current),
          baseFontSize: baseFontSizeRef.current,
        });
        log?.("mirror.grid", { ...result });
      },
      proposeDimensions: () => undefined,
    } as unknown as FitAddon;
  };
}
