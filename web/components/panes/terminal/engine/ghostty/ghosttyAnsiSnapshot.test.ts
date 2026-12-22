// 真 WASM 往返：A 终端喂夹具 → serializeGridToAnsi → 写进同尺寸的 B 终端 → 文本 / 样式 / 光标一致。
import { beforeAll, describe, expect, it } from "vitest";
// @ts-expect-error 测试运行在 Node；前端 tsconfig 刻意不引入 @types/node。
import { readFileSync } from "node:fs";
import { loadGhosttyRuntime, type GhosttyRuntime } from "./ghosttyRuntime";
import { GhosttyVtCore } from "./ghosttyVtCore";
import { serializeGridToAnsi, sgrFor } from "./ghosttyAnsiSnapshot";
import { tuiRedrawFixture, unicodeWidthFixture, wideLinesFixture } from "@/dev/terminalEngineFixtures";

let runtime: GhosttyRuntime;

beforeAll(async () => {
  runtime = await loadGhosttyRuntime({ wasmBinary: readFileSync("node_modules/ghostty-web/ghostty-vt.wasm") });
});

async function roundTrip(data: string, cols: number, rows: number) {
  const source = await GhosttyVtCore.create(runtime, { cols, rows });
  source.write(data);
  const ansi = serializeGridToAnsi(source.grid);
  const target = await GhosttyVtCore.create(runtime, { cols, rows });
  target.write(ansi);
  return { source, target, ansi };
}

function styleAt(core: GhosttyVtCore, row: number, col: number) {
  core.terminal.update();
  const cell = core.terminal.getViewport()[row * core.cols + col];
  return { fg: [cell.fg_r, cell.fg_g, cell.fg_b], bg: [cell.bg_r, cell.bg_g, cell.bg_b], flags: cell.flags };
}

describe("serializeGridToAnsi (real WASM round trip)", () => {
  it("restores text, scrollback and cursor", async () => {
    const lines = Array.from({ length: 40 }, (_, i) => `\x1b[3${i % 7}mline ${i}\x1b[0m`).join("\r\n");
    const { source, target } = await roundTrip(`${lines}\r\n$ ls`, 30, 10);
    expect(target.snapshot()).toEqual(source.snapshot());
    expect(styleAt(target, 0, 0)).toEqual(styleAt(source, 0, 0));
  });

  it("preserves bold / underline / truecolor and wide characters", async () => {
    const { source, target } = await roundTrip(unicodeWidthFixture(), 40, 16);
    expect(target.viewportText()).toEqual(source.viewportText());
    const styled = await roundTrip("\x1b[1;4;38;2;10;20;30;48;5;196mX\x1b[0m Y", 10, 2);
    expect(styleAt(styled.target, 0, 0)).toEqual(styleAt(styled.source, 0, 0));
    expect(styleAt(styled.target, 0, 2)).toEqual(styleAt(styled.source, 0, 2));
  });

  it("keeps soft-wrapped viewport lines wrapped", async () => {
    const { source, target } = await roundTrip(wideLinesFixture(2, 50), 20, 8);
    expect(target.viewportText()).toEqual(source.viewportText());
    target.resize(60, 8);
    expect(target.viewportText()[0]).toHaveLength(50);
  });

  it("restores a TUI on the alternate screen", async () => {
    const frames = tuiRedrawFixture(2, 60, 20);
    const live = frames.slice(0, frames.lastIndexOf("\x1b[?2004l"));
    const { source, target } = await roundTrip(live, 60, 20);
    expect(target.terminal.isAlternateScreen()).toBe(true);
    expect(target.viewportText()).toEqual(source.viewportText());
    expect(target.cursor()).toEqual(source.cursor());
  });

  it("treats default colors as SGR 39/49 via core.serialize()", async () => {
    const core = await GhosttyVtCore.create(runtime, { cols: 10, rows: 2 });
    core.write("plain");
    expect(core.serialize()).toBe("plain\r\n\x1b[1;6H");
  });

  it("emits compact SGR", () => {
    expect(sgrFor({ fg: null, bg: null, flags: 0 })).toBe("\x1b[0m");
    expect(sgrFor({ fg: 0x0a141e, bg: null, flags: 1 })).toBe("\x1b[0;1;38;2;10;20;30m");
  });
});
