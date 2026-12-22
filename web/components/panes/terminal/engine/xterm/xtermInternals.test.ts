import { describe, expect, it, vi } from "vitest";
import type { Terminal } from "@xterm/xterm";
import { readXtermCellSize, remeasureXtermCharSize } from "./xtermInternals";

describe("remeasureXtermCharSize", () => {
  it("asks xterm's char size service to measure again", () => {
    const measure = vi.fn();
    expect(remeasureXtermCharSize({ _core: { _charSizeService: { measure } } } as unknown as Terminal)).toBe(true);
    expect(measure).toHaveBeenCalledTimes(1);
  });

  it("degrades quietly when the private service is missing or throws", () => {
    expect(remeasureXtermCharSize({} as Terminal)).toBe(false);
    const throwing = { _core: { _charSizeService: { measure: () => { throw new Error("disposed"); } } } };
    expect(remeasureXtermCharSize(throwing as unknown as Terminal)).toBe(false);
  });
});

describe("readXtermCellSize", () => {
  it("reads the render service's css cell size", () => {
    const term = { _core: { _renderService: { dimensions: { css: { cell: { width: 8, height: 17 } } } } } };
    expect(readXtermCellSize(term as unknown as Terminal)).toEqual({ width: 8, height: 17 });
  });

  it("returns null before the renderer has measured", () => {
    expect(readXtermCellSize({} as Terminal)).toBeNull();
    const zero = { _core: { _renderService: { dimensions: { css: { cell: { width: 0, height: 17 } } } } } };
    expect(readXtermCellSize(zero as unknown as Terminal)).toBeNull();
  });
});
