// Windows ConPTY 行数增长补偿：真 WASM + 假 build 号 + ConPTY 风格整屏重画字节流。
import { beforeAll, describe, expect, it } from "vitest";
// @ts-expect-error 测试运行在 Node；前端 tsconfig 刻意不引入 @types/node。
import { readFileSync } from "node:fs";
import { loadGhosttyRuntime, type GhosttyRuntime } from "./ghosttyRuntime";
import { GhosttyVtCore } from "./ghosttyVtCore";
import { isConptyHost, resizeLikeConpty, type ConptyResizeTarget } from "./ghosttyConptyResize";

let runtime: GhosttyRuntime;

beforeAll(async () => {
  runtime = await loadGhosttyRuntime({ wasmBinary: readFileSync("node_modules/ghostty-web/ghostty-vt.wasm") });
});

function target(core: GhosttyVtCore): ConptyResizeTarget {
  return {
    get cols() { return core.cols; },
    get rows() { return core.rows; },
    isAlternateScreen: () => core.terminal.isAlternateScreen(),
    scrollbackLength: () => core.terminal.getScrollbackLength(),
    cursor: () => core.cursor(),
    resize: (cols, rows) => core.resize(cols, rows),
    writeRaw: (data) => core.terminal.write(data),
  };
}

/** ConPTY 在尺寸变化后按自己的视图整屏重画：回 home、逐行重写 + EL、最后定位光标。 */
function conptyRepaint(rows: string[], cursor: { x: number; y: number }): string {
  return `\x1b[H${rows.map((row) => `${row}\x1b[K`).join("\r\n")}\x1b[${cursor.y + 1};${cursor.x + 1}H`;
}

async function shellWithHistory(): Promise<GhosttyVtCore> {
  const core = await GhosttyVtCore.create(runtime, { cols: 20, rows: 4 });
  for (let i = 0; i < 6; i++) core.write(`L${i}\r\n`);
  core.write("$ ");
  return core;
}

describe("isConptyHost", () => {
  it("matches XtermEngine's windowsPty condition", () => {
    expect(isConptyHost(22631, "Win32")).toBe(true);
    expect(isConptyHost(0, "Win32")).toBe(false);
    expect(isConptyHost(undefined, "Win32")).toBe(false);
    expect(isConptyHost(22631, "MacIntel")).toBe(false);
  });
});

describe("resizeLikeConpty (real WASM)", () => {
  it("without compensation, libghostty-vt pulls scrollback down and the ConPTY repaint loses those lines", async () => {
    const core = await shellWithHistory();
    core.resize(20, 6);
    core.write(conptyRepaint(["L3", "L4", "L5", "$", "", ""], { x: 2, y: 3 }));
    const snapshot = core.snapshot();
    // L1 / L2 被拉回屏幕又被重画覆盖：既不在回滚也不在屏幕上。
    expect([...snapshot.scrollback, ...snapshot.viewport]).not.toContain("L1");
  });

  it("keeps scrollback intact and adds blank rows at the bottom, like xterm windowsPty", async () => {
    const core = await shellWithHistory();
    const pushedBack = resizeLikeConpty(target(core), 20, 6);
    expect(pushedBack).toBe(2);
    expect(core.snapshot().scrollback).toEqual(["L0", "L1", "L2"]);
    expect(core.viewportText()).toEqual(["L3", "L4", "L5", "$", "", ""]);
    expect(core.cursor()).toEqual({ x: 2, y: 3 });
    core.write(conptyRepaint(["L3", "L4", "L5", "$", "", ""], { x: 2, y: 3 }));
    const after = core.snapshot();
    expect(after.scrollback).toEqual(["L0", "L1", "L2"]);
    expect(after.viewport).toEqual(["L3", "L4", "L5", "$", "", ""]);
  });

  it("is a plain resize when shrinking, on the alternate screen, or with nothing to pull", async () => {
    const shrink = await shellWithHistory();
    expect(resizeLikeConpty(target(shrink), 20, 3)).toBe(0);
    expect(shrink.rows).toBe(3);

    const alt = await shellWithHistory();
    alt.write("\x1b[?1049h\x1b[HTUI");
    expect(resizeLikeConpty(target(alt), 20, 8)).toBe(0);
    expect(alt.viewportText()[0]).toBe("TUI");

    const fresh = await GhosttyVtCore.create(runtime, { cols: 20, rows: 4 });
    fresh.write("one");
    expect(resizeLikeConpty(target(fresh), 20, 8)).toBe(0);
    expect(fresh.viewportText()[0]).toBe("one");
  });

  it("handles width and height changing together", async () => {
    const core = await shellWithHistory();
    expect(resizeLikeConpty(target(core), 30, 6)).toBe(2);
    expect(core.cols).toBe(30);
    expect(core.snapshot().scrollback).toEqual(["L0", "L1", "L2"]);
  });
});
