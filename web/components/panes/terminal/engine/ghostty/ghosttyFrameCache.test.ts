import type { GhosttyCell } from "ghostty-web";
import { describe, expect, it, vi } from "vitest";
import { installFrameCache } from "./ghosttyFrameCache";

const cell = (codepoint: number, extra: Partial<GhosttyCell> = {}): GhosttyCell =>
  ({ codepoint, flags: 0, width: 1, hyperlink_id: 0, grapheme_len: 0, ...extra }) as GhosttyCell;

class FakeBuffer {
  cells = [cell(65), cell(66), cell(67), cell(68)];
  update = vi.fn();
  getViewport = vi.fn(() => this.cells);
  getDimensions() { return { cols: 2, rows: 2 }; }
  getLine(_row: number): GhosttyCell[] | null { throw new Error("slow path used"); }
}

describe("installFrameCache", () => {
  it("decodes the viewport once per frame and restores getLine afterwards", () => {
    const buffer = new FakeBuffer();
    const seen: string[] = [];
    const renderer = {
      render(target: FakeBuffer) {
        for (const row of [0, 1, 0]) seen.push(String.fromCodePoint(...target.getLine(row)!.map((c) => c.codepoint)));
        expect(target.getLine(2)).toBeNull();
      },
    };
    installFrameCache(renderer);
    renderer.render(buffer);
    expect(seen).toEqual(["AB", "CD", "AB"]);
    expect(buffer.getViewport).toHaveBeenCalledTimes(1);
    expect(() => buffer.getLine(0)).toThrow("slow path used");
    // 下一帧必须重新解码，不能用旧内容。
    buffer.cells = [cell(69), cell(70), cell(71), cell(72)];
    renderer.render(buffer);
    expect(seen.slice(3)).toEqual(["EF", "GH", "EF"]);
  });

  it("skips only blanks that would draw nothing", () => {
    const draw = vi.fn();
    const renderer = { render() {}, renderCellText: draw };
    installFrameCache(renderer);
    renderer.renderCellText(cell(32), 0, 0);
    renderer.renderCellText(cell(0), 0, 0);
    expect(draw).not.toHaveBeenCalled();
    renderer.renderCellText(cell(65), 0, 0);
    renderer.renderCellText(cell(32, { flags: 4 }), 0, 0);
    renderer.renderCellText(cell(32, { flags: 8 }), 0, 0);
    renderer.renderCellText(cell(32, { hyperlink_id: 3 }), 0, 0);
    expect(draw).toHaveBeenCalledTimes(4);
  });
});
