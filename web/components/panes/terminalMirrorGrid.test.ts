import { afterEach, describe, expect, it, vi } from "vitest";
import type { FitAddon } from "@xterm/addon-fit";
import type { Terminal } from "@xterm/xterm";
import { _resetPtyGeometryForTest, notePtyGeometry } from "@/services/terminalPtyGeometry";
import { createTerminalLayoutScheduler } from "./terminalLayoutScheduler";
import {
  applyMirrorGrid,
  fittingFontSize,
  followPtyGeometry,
  MIRROR_MIN_FONT_SIZE,
  mirrorAwareFitAddon,
  type CellSize,
  type MirrorGridTerminal,
} from "./terminalMirrorGrid";

/** 等宽字体近似：格宽 0.6em、行高 1.2em（与真实 xterm 量级一致）。 */
const CELL_W = 0.6;
const CELL_H = 1.2;
const cellAt = (size: number): CellSize => ({ width: size * CELL_W, height: size * CELL_H });

/** 假 xterm：resize 改 cols/rows，单元格随 options.fontSize 线性变化。 */
function fakeTerminal(cols = 80, rows = 24, fontSize = 14): MirrorGridTerminal & { resize: ReturnType<typeof vi.fn> } {
  const term = {
    cols,
    rows,
    options: { fontSize, scrollback: 1000 },
    resize: vi.fn((nextCols: number, nextRows: number) => {
      term.cols = nextCols;
      term.rows = nextRows;
    }),
  };
  return term;
}

const measure = (term: MirrorGridTerminal) => cellAt(term.options.fontSize ?? 14);

function fakeHost(width: number, height: number) {
  return { clientWidth: width, clientHeight: height, style: { overflow: "" } };
}

describe("fittingFontSize", () => {
  it("picks the largest size (step 0.5) whose grid fits the container", () => {
    // 120 列 × 0.6 × s ≤ 600 → s ≤ 8.33；40 行 × 1.2 × s ≤ 600 → s ≤ 12.5
    expect(fittingFontSize({ cols: 120, rows: 40, width: 600, height: 600, maxSize: 14, minSize: 6, cellAt })).toBe(8);
  });

  it("never exceeds the base size when the grid easily fits", () => {
    expect(fittingFontSize({ cols: 40, rows: 10, width: 2000, height: 2000, maxSize: 13, minSize: 6, cellAt })).toBe(13);
  });

  it("clamps to the minimum when even the minimum does not fit", () => {
    expect(fittingFontSize({ cols: 400, rows: 100, width: 300, height: 200, maxSize: 14, minSize: 6, cellAt })).toBe(6);
  });
});

describe("applyMirrorGrid", () => {
  it("adopts the PTY grid instead of fitting the container, scaling the font to fit", () => {
    const term = fakeTerminal();
    const fit = { fit: vi.fn() };
    const host = fakeHost(614, 600); // 600px usable after the 14px scrollbar

    const result = applyMirrorGrid(term, fit, host, { geometry: { cols: 120, rows: 40 }, baseFontSize: 14, measureCell: measure });

    expect(fit.fit).not.toHaveBeenCalled();
    expect(term.resize).toHaveBeenCalledWith(120, 40);
    expect([term.cols, term.rows]).toEqual([120, 40]);
    expect(result).toMatchObject({ mode: "pty-grid", fontSize: 8, overflow: false });
    expect(term.options.fontSize).toBe(8);
    expect(host.style.overflow).toBe("");
  });

  it("follows a PTY resize on the next layout pass", () => {
    const term = fakeTerminal();
    const host = fakeHost(614, 600);
    applyMirrorGrid(term, { fit: vi.fn() }, host, { geometry: { cols: 120, rows: 40 }, baseFontSize: 14, measureCell: measure });
    applyMirrorGrid(term, { fit: vi.fn() }, host, { geometry: { cols: 60, rows: 20 }, baseFontSize: 14, measureCell: measure });

    expect([term.cols, term.rows]).toEqual([60, 20]);
    expect(term.options.fontSize).toBe(14);
  });

  it("steps down when the measured cell is larger than the linear estimate", () => {
    const term = fakeTerminal();
    // 实测格宽按整像素向上取整：线性推算选中的字号放不下，需要再降。
    const rounded = (t: MirrorGridTerminal) => {
      const c = cellAt(t.options.fontSize ?? 14);
      return { width: Math.ceil(c.width), height: Math.ceil(c.height) };
    };
    const result = applyMirrorGrid(term, { fit: vi.fn() }, fakeHost(614, 600), {
      geometry: { cols: 120, rows: 40 },
      baseFontSize: 14,
      measureCell: rounded,
    });
    expect(120 * rounded(term).width).toBeLessThanOrEqual(600);
    expect(result.overflow).toBe(false);
  });

  it("scrolls instead of re-wrapping when the minimum font still overflows", () => {
    const term = fakeTerminal();
    const host = fakeHost(214, 200);
    const result = applyMirrorGrid(term, { fit: vi.fn() }, host, { geometry: { cols: 200, rows: 60 }, baseFontSize: 14, measureCell: measure });

    expect([term.cols, term.rows]).toEqual([200, 60]);
    expect(result).toMatchObject({ fontSize: MIRROR_MIN_FONT_SIZE, overflow: true });
    expect(host.style.overflow).toBe("auto");
  });

  it("falls back to a local fit at the base font when the PTY grid is unknown", () => {
    const term = fakeTerminal(80, 24, 9);
    const fit = { fit: vi.fn() };
    const result = applyMirrorGrid(term, fit, fakeHost(614, 600), { geometry: null, baseFontSize: 14, measureCell: measure });

    expect(fit.fit).toHaveBeenCalledOnce();
    expect(term.resize).not.toHaveBeenCalled();
    expect(term.options.fontSize).toBe(14);
    expect(result.mode).toBe("local-fit");
  });
});

/** Scheduler + registry wiring, as useTerminalInstanceInit assembles it. */
describe("passive mirror layout wiring", () => {
  afterEach(() => _resetPtyGeometryForTest());

  function renderableHost(width: number, height: number): HTMLElement {
    const host = document.createElement("div");
    document.body.appendChild(host);
    Object.defineProperty(host, "clientWidth", { configurable: true, value: width });
    Object.defineProperty(host, "clientHeight", { configurable: true, value: height });
    Object.defineProperty(host, "getBoundingClientRect", {
      configurable: true,
      value: () => ({ width, height, top: 0, left: 0, right: width, bottom: height, x: 0, y: 0, toJSON: () => {} }),
    });
    return host;
  }

  function setup({ passive, canResizeBackend = () => passive ? false : true }: { passive: boolean; canResizeBackend?: () => boolean }) {
    const term = fakeTerminal();
    // 主视图路径：FitAddon 按容器提议 100×30。
    const fitAddon = {
      fit: vi.fn(() => term.resize(100, 30)),
      proposeDimensions: vi.fn(() => ({ cols: 100, rows: 30 })),
    };
    const host = renderableHost(614, 600);
    // 假 xterm 没有渲染尺寸：给它挂上随字号变化的单元格（同 readTerminalCellSize 读的私有字段）。
    Object.defineProperty(term, "_core", {
      get: () => ({ _renderService: { dimensions: { css: { cell: measure(term) } } } }),
    });
    const resizeBackend = vi.fn();
    const scheduler = createTerminalLayoutScheduler({
      getTerminal: () => term as unknown as Terminal,
      getFitAddon: mirrorAwareFitAddon(
        { current: fitAddon as unknown as FitAddon },
        { current: host },
        { current: "session-1" },
        { current: 14 },
        () => passive,
        () => term as unknown as Terminal,
      ),
      getHost: () => host,
      getSessionId: () => "session-1",
      isActive: () => true,
      canResizeBackend,
      repaint: vi.fn(),
      resizeBackend,
      logger: vi.fn(),
    });
    const unfollow = followPtyGeometry(() => "session-1", () => passive, () => {
      scheduler.flush("pty.geometry", { force: true });
    });
    return { term, fitAddon, resizeBackend, scheduler, unfollow };
  }

  it("mirror renders at the PTY grid and follows live PTY resizes without touching the PTY", () => {
    vi.useFakeTimers();
    notePtyGeometry("session-1", 120, 40);
    const { term, fitAddon, resizeBackend, scheduler, unfollow } = setup({ passive: true });

    scheduler.flush("initial.fit", { force: true, forceBackendSync: true, allowInactive: true });
    expect([term.cols, term.rows]).toEqual([120, 40]);
    expect(term.options.fontSize).toBe(8);
    expect(fitAddon.fit).not.toHaveBeenCalled();

    // 主视图把 PTY 拉宽：镜像立即跟随，并重新挑字号。
    notePtyGeometry("session-1", 200, 50);
    expect([term.cols, term.rows]).toEqual([200, 50]);
    expect(term.options.fontSize).toBe(MIRROR_MIN_FONT_SIZE);

    // 其他会话的 resize 与它无关。
    notePtyGeometry("session-2", 40, 10);
    expect([term.cols, term.rows]).toEqual([200, 50]);

    scheduler.redrawBackend();
    vi.advanceTimersByTime(1000);
    expect(resizeBackend).not.toHaveBeenCalled();
    unfollow();
    scheduler.dispose();
  });

  it("never runs verify refits against the container for a passive mirror", () => {
    vi.useFakeTimers();
    notePtyGeometry("session-1", 120, 40);
    const { term, fitAddon, scheduler, unfollow } = setup({ passive: true });
    scheduler.flush("initial.fit", { force: true, allowInactive: true });
    vi.advanceTimersByTime(2000);
    expect([term.cols, term.rows]).toEqual([120, 40]);
    expect(fitAddon.proposeDimensions).not.toHaveBeenCalled();
    unfollow();
    scheduler.dispose();
  });

  it("primary (driving) view keeps fitting its container and resizing the PTY", () => {
    notePtyGeometry("session-1", 120, 40);
    const { term, fitAddon, resizeBackend, scheduler, unfollow } = setup({ passive: false });

    scheduler.flush("initial.fit", { force: true, forceBackendSync: true, allowInactive: true });
    expect(fitAddon.fit).toHaveBeenCalledOnce();
    expect([term.cols, term.rows]).toEqual([100, 30]);
    expect(term.options.fontSize).toBe(14);
    expect(resizeBackend).toHaveBeenCalledWith(100, 30);

    // PTY 网格通知不影响主视图。
    notePtyGeometry("session-1", 200, 50);
    expect([term.cols, term.rows]).toEqual([100, 30]);
    unfollow();
    scheduler.dispose();
  });
});
