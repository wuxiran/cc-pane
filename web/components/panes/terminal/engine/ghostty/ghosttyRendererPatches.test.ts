import { describe, expect, it, vi } from "vitest";
import type { GhosttyCell } from "ghostty-web";
import { blockGlyphRects, installBlockGlyphs } from "./ghosttyBlockGlyphs";
import { cellMetricsFrom } from "./ghosttyFontMetrics";

describe("cellMetricsFrom", () => {
  const measured = {
    width: 7.2, fontBoundingBoxAscent: 11, fontBoundingBoxDescent: 2.8,
    actualBoundingBoxAscent: 9, actualBoundingBoxDescent: 0,
  };

  it("snaps to device pixels instead of rounding the width up to a whole CSS pixel", () => {
    expect(cellMetricsFrom(measured, 12, 2)).toEqual({ width: 7, height: 14, baseline: 11 });
    expect(cellMetricsFrom(measured, 12, 1)).toEqual({ width: 7, height: 14, baseline: 11 });
    expect(cellMetricsFrom(measured, 12, 1.25).width).toBeCloseTo(7.2);
  });

  it("falls back to the ink box when the font box is unavailable", () => {
    const { width, actualBoundingBoxAscent, actualBoundingBoxDescent } = measured;
    expect(cellMetricsFrom({ width, actualBoundingBoxAscent, actualBoundingBoxDescent }, 10, 1).height).toBe(11);
  });
});

describe("block glyphs", () => {
  it("covers every block element except the shades", () => {
    for (let code = 0x2580; code <= 0x259f; code++) {
      const shade = code >= 0x2591 && code <= 0x2593;
      expect(blockGlyphRects(code) === null, code.toString(16)).toBe(shade);
    }
    expect(blockGlyphRects(0x2588)).toEqual([[0, 0, 8, 8]]);
    expect(blockGlyphRects(0x2584)).toEqual([[0, 4, 8, 4]]);
    expect(blockGlyphRects(0x258c)).toEqual([[0, 0, 4, 8]]);
    expect(blockGlyphRects(0x41)).toBeNull();
  });

  it("fills vertically adjacent cells without a gap and leaves other glyphs alone", () => {
    const fillRect = vi.fn();
    const text = vi.fn();
    const renderer = {
      ctx: { fillRect } as unknown as CanvasRenderingContext2D,
      metrics: { width: 7.2, height: 14.4 },
      devicePixelRatio: 1.25,
      theme: {},
      rgbToCSS: () => "",
      isInSelection: () => false,
      renderCellText: text,
    };
    installBlockGlyphs(renderer);
    const cell = { codepoint: 0x2588, grapheme_len: 0, hyperlink_id: 0, flags: 0 } as GhosttyCell;
    renderer.renderCellText(cell, 1, 0);
    renderer.renderCellText(cell, 1, 1);
    const [[, topA, , heightA], [, topB]] = fillRect.mock.calls as [number, number, number, number][];
    expect(topA + heightA).toBeCloseTo(topB);
    renderer.renderCellText({ ...cell, codepoint: 0x41 }, 0, 0);
    expect(text).toHaveBeenCalledTimes(1);
  });
});
