// 直接在 Node / jsdom 里跑真 libghostty-vt WASM（ghostty-web 自带的 ghostty-vt.wasm），
// 不打桩：喂字节 → 断言网格文本 / 光标 / 钩子派发 / resize。
import { beforeAll, describe, expect, it, vi } from "vitest";
// @ts-expect-error 测试运行在 Node；前端 tsconfig 刻意不引入 @types/node。
import { readFileSync } from "node:fs";
import { loadGhosttyRuntime, type GhosttyRuntime } from "./ghosttyRuntime";
import { GhosttyVtCore } from "./ghosttyVtCore";
import { snapshotToText } from "./ghosttyGrid";
import {
  CJK_SAMPLES,
  EMOJI_SAMPLES,
  tuiRedrawFixture,
  unicodeWidthFixture,
  wideLinesFixture,
} from "@/dev/terminalEngineFixtures";

let runtime: GhosttyRuntime;

beforeAll(async () => {
  const bytes: Uint8Array = readFileSync("node_modules/ghostty-web/ghostty-vt.wasm");
  runtime = await loadGhosttyRuntime({ wasmBinary: bytes });
  expect(runtime.wasmBytes).toBeGreaterThan(100_000);
});

function core(cols = 20, rows = 5): Promise<GhosttyVtCore> {
  return GhosttyVtCore.create(runtime, { cols, rows, scrollback: 1000 });
}

describe("GhosttyVtCore (real WASM)", () => {
  it("renders plain text with LF not implying CR", async () => {
    const term = await core();
    term.write("ab\nc\r\nd");
    expect(term.viewportText().slice(0, 3)).toEqual(["ab", "  c", "d"]);
    expect(term.cursor()).toEqual({ x: 1, y: 2 });
    term.dispose();
  });

  it("accepts UTF-8 bytes split mid-character", async () => {
    const term = await core();
    term.hooks.registerCsiHandler({ final: "n" }, () => true);
    const bytes = new TextEncoder().encode(`${CJK_SAMPLES[0]}\x1b[6n!`);
    term.write(bytes.slice(0, 4));
    term.write(bytes.slice(4));
    expect(term.viewportText()[0]).toBe(`${CJK_SAMPLES[0]}!`);
    term.dispose();
  });

  it("gives CJK and emoji double width", async () => {
    const term = await core(30, 4);
    term.write(`${CJK_SAMPLES[0]}|\r\n${EMOJI_SAMPLES[0]}|\r\né|`);
    const [cjk, emoji, combining] = term.viewportText();
    expect(cjk).toBe(`${CJK_SAMPLES[0]}|`);
    expect(emoji).toBe(`${EMOJI_SAMPLES[0]}|`);
    expect(combining).toBe("é|");
    // 4 个宽字 = 8 列，'|' 落在第 9 列。
    term.write("\x1b[1;1H");
    term.write(CJK_SAMPLES[0]);
    expect(term.cursor().x).toBe(8);
    term.dispose();
  });

  it("keeps ZWJ sequences as one grapheme", async () => {
    const term = await core(30, 2);
    term.write(`${EMOJI_SAMPLES[2]}|`);
    expect(term.viewportText()[0]).toBe(`${EMOJI_SAMPLES[2]}|`);
    term.dispose();
  });

  it("answers CPR itself when no hook is registered", async () => {
    const term = await core();
    term.write("abc\x1b[6n");
    expect(term.drainResponses()).toEqual(["\x1b[1;4R"]);
    term.dispose();
  });

  it("lets hooks take over CPR so the emulator does not double-reply", async () => {
    const term = await core();
    const handler = vi.fn(() => true);
    term.hooks.registerCsiHandler({ final: "n" }, handler);
    term.write("abc\x1b[6n");
    expect(handler).toHaveBeenCalledWith([6]);
    expect(term.drainResponses()).toEqual([]);
    expect(term.viewportText()[0]).toBe("abc");
    term.dispose();
  });

  it("dispatches OSC color queries and does not print them", async () => {
    const term = await core();
    const handler = vi.fn(() => true);
    term.hooks.registerOscHandler(11, handler);
    term.write("x\x1b]11;?\x1b\\y");
    expect(handler).toHaveBeenCalledWith("?");
    expect(term.viewportText()[0]).toBe("xy");
    term.dispose();
  });

  it("switches to the alternate screen and restores the primary", async () => {
    const term = await core(100, 30);
    term.write("primary prompt$ ");
    const frames = tuiRedrawFixture(3, 100, 30);
    term.write(frames.slice(0, frames.lastIndexOf("\x1b[?2004l")));
    expect(term.terminal.isAlternateScreen()).toBe(true);
    expect(term.viewportText()[0]).toMatch(/^\+-+\+$/);
    expect(term.viewportText()[29]).toMatch(/^ > x{2}/);
    term.write("\x1b[?2004l\x1b[?25h\x1b[?1049l");
    expect(term.terminal.isAlternateScreen()).toBe(false);
    expect(term.viewportText()[0]).toBe("primary prompt$");
    term.dispose();
  });

  it("pushes overflow into scrollback", async () => {
    const term = await core(20, 3);
    for (let i = 0; i < 10; i++) term.write(`line${i}\r\n`);
    const snapshot = term.snapshot();
    expect(snapshot.scrollback.slice(-3)).toEqual(["line5", "line6", "line7"]);
    expect(snapshot.viewport).toEqual(["line8", "line9", ""]);
    term.dispose();
  });

  it("reflows soft-wrapped lines on resize", async () => {
    const term = await core(40, 10);
    term.write(wideLinesFixture(2, 60));
    const before = snapshotToText(term.snapshot());
    expect(before.split("\n")).toHaveLength(4);
    term.resize(80, 10);
    const after = snapshotToText(term.snapshot()).split("\n");
    expect(after).toHaveLength(2);
    expect(after[0]).toHaveLength(60);
    expect(term.cols).toBe(80);
    term.dispose();
  });

  it("isolates terminals: a new terminal never shows a freed one's cells", async () => {
    const first = await core(10, 3);
    first.write("XXXXXXXXXX\r\nYYYYYYYYYY");
    first.dispose();
    const second = await core(10, 3);
    second.write("ab\r\nc");
    expect(second.viewportText()).toEqual(["ab", "c", ""]);
    second.dispose();
  });

  it("keeps roughly the requested number of scrollback lines", async () => {
    const term = await GhosttyVtCore.create(runtime, { cols: 100, rows: 30, scrollback: 2000 });
    for (let i = 0; i < 6000; i++) term.write(`line ${i}\r\n`);
    const kept = term.terminal.getScrollbackLength();
    // 按 page 粒度裁剪，保留行数是近似值。
    expect(kept).toBeGreaterThanOrEqual(1800);
    expect(kept).toBeLessThan(3000);
    term.dispose();
  });

  it("RIS clears screen and scrollback in place", async () => {
    const term = await core(10, 3);
    for (let i = 0; i < 10; i++) term.write(`row${i}\r\n`);
    term.write("\x1bc\x1b[3J");
    expect(term.snapshot()).toMatchObject({ scrollback: [], viewport: ["", "", ""] });
    term.write("ok");
    expect(term.viewportText()[0]).toBe("ok");
    term.dispose();
  });

  it("renders the unicode width fixture without dropping samples", async () => {
    const term = await core(40, 20);
    term.write(unicodeWidthFixture());
    const lines = term.viewportText().filter(Boolean);
    expect(lines).toHaveLength(13);
    for (const line of lines) expect(line.endsWith("|")).toBe(true);
    term.dispose();
  });
});
