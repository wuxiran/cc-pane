// GhosttyView 适配层单测：ghostty-web 的 Terminal 依赖 Canvas2D（jsdom 无实现），
// 这里用假 Terminal 替身只验证适配逻辑——钩子过滤、写回调、fit、滚轮上报、reset。
// 真 WASM 的解析 / 网格行为由 ghosttyVtCore.test.ts 覆盖。
import { describe, expect, it, vi } from "vitest";
import type { GhosttyRuntime } from "./ghosttyRuntime";
import { GhosttyView } from "./ghosttyView";
import { encodeWheelReport } from "./ghosttyMouseWheel";
import { GHOSTTY_CAPABILITIES } from "./ghosttyCapabilities";

class FakeTerminal {
  static last: FakeTerminal;
  cols = 80;
  rows = 24;
  written: (string | Uint8Array)[] = [];
  inputs: string[] = [];
  wheel?: (event: WheelEvent) => boolean;
  modes = new Set<number>();
  buffer = { active: { cursorX: 3, cursorY: 4 } };
  wasmTerm = { getMode: (mode: number) => this.modes.has(mode) };
  renderer = {
    getCanvas: () => ({ getBoundingClientRect: () => ({ left: 0, top: 0 }) }),
    getMetrics: () => ({ width: 10, height: 20 }),
  };
  constructor(readonly options: Record<string, unknown>) {
    FakeTerminal.last = this;
  }
  loadAddon = vi.fn();
  open = vi.fn();
  write(data: string | Uint8Array, callback?: () => void) {
    this.written.push(data);
    callback?.();
  }
  input(data: string) {
    this.inputs.push(data);
  }
  resize(cols: number, rows: number) {
    this.cols = cols;
    this.rows = rows;
  }
  attachCustomWheelEventHandler(handler: (event: WheelEvent) => boolean) {
    this.wheel = handler;
  }
  dispose = vi.fn();
  reset = vi.fn();
}

class FakeFitAddon {
  proposeDimensions = vi.fn(() => ({ cols: 120, rows: 40 }));
}

function fakeRuntime(): GhosttyRuntime {
  return {
    module: { Terminal: FakeTerminal, FitAddon: FakeFitAddon },
    wasmModule: {},
    wasmBytes: 1,
    createGhostty: vi.fn(async () => ({ marker: "ghostty" })),
  } as unknown as GhosttyRuntime;
}

async function createView() {
  const runtime = fakeRuntime();
  const view = await GhosttyView.create(document.createElement("div"), { runtime, fontSize: 13 });
  return { view, runtime, term: FakeTerminal.last };
}

describe("GhosttyView adapter", () => {
  it("creates a dedicated ghostty instance per view and opens the terminal", async () => {
    const { runtime, term } = await createView();
    expect(runtime.createGhostty).toHaveBeenCalledTimes(1);
    expect(term.options).toMatchObject({ fontSize: 13, ghostty: { marker: "ghostty" } });
    expect(term.open).toHaveBeenCalled();
    expect(term.loadAddon).toHaveBeenCalled();
  });

  it("passes bytes straight through when no hooks are registered", async () => {
    const { view, term } = await createView();
    const bytes = new Uint8Array([104, 105]);
    view.write(bytes);
    expect(term.written).toEqual([bytes]);
  });

  it("filters handled sequences through parser hooks and still fires the callback", async () => {
    const { view, term } = await createView();
    const cpr = vi.fn(() => true);
    view.parser.registerCsiHandler({ final: "n" }, cpr);
    const callback = vi.fn();
    view.write("\x1b[6n", callback);
    expect(term.written).toEqual([]);
    expect(callback).toHaveBeenCalledTimes(1);
    view.write(new TextEncoder().encode("a\x1b[6nb"));
    expect(term.written).toEqual(["ab"]);
    expect(cpr).toHaveBeenCalledTimes(2);
    expect(view.cursor).toEqual({ x: 3, y: 4 });
  });

  it("fits to the proposed dimensions", async () => {
    const { view } = await createView();
    expect(view.fit()).toEqual({ cols: 120, rows: 40 });
    expect(view.cols).toBe(120);
  });

  it("reports wheel only when the app enabled mouse tracking", async () => {
    const { term } = await createView();
    const event = { deltaY: -33, clientX: 25, clientY: 45 } as WheelEvent;
    expect(term.wheel?.(event)).toBe(false);
    term.modes.add(1000).add(1006);
    expect(term.wheel?.(event)).toBe(true);
    expect(term.inputs).toEqual(["\x1b[<64;3;3M"]);
  });

  it("resets via RIS instead of recreating the WASM terminal", async () => {
    const { view, term } = await createView();
    view.parser.registerCsiHandler({ final: "n" }, () => true);
    view.write("\x1b[");
    view.reset();
    expect(term.reset).not.toHaveBeenCalled();
    expect(term.written[term.written.length - 1]).toBe("\x1bc\x1b[3J");
    view.write("6n");
    expect(term.written[term.written.length - 1]).toBe("6n");
  });

  it("ignores writes after dispose", async () => {
    const { view, term } = await createView();
    view.dispose();
    view.dispose();
    view.write("x");
    expect(term.written).toEqual([]);
    expect(term.dispose).toHaveBeenCalledTimes(1);
  });
});

describe("encodeWheelReport", () => {
  const modes = (...enabled: number[]) => (mode: number) => enabled.includes(mode);

  it("returns null without mouse tracking", () => {
    expect(encodeWheelReport(100, 0, 0, modes())).toBeNull();
    expect(encodeWheelReport(0, 0, 0, modes(1000))).toBeNull();
  });

  it("encodes SGR wheel up / down with clamped repeat", () => {
    expect(encodeWheelReport(-10, 0, 0, modes(1002, 1006))).toBe("\x1b[<64;1;1M");
    expect(encodeWheelReport(1000, 4, 9, modes(1003, 1006))).toBe("\x1b[<65;5;10M".repeat(5));
  });

  it("falls back to X10 encoding", () => {
    expect(encodeWheelReport(-33, 0, 0, modes(1000))).toBe("\x1b[M`!!");
  });
});

describe("GHOSTTY_CAPABILITIES", () => {
  it("declares unsupported features honestly", () => {
    expect(GHOSTTY_CAPABILITIES).toMatchObject({
      gpuRenderer: false,
      inlineImages: false,
      serialize: true,
      parserHooks: true,
      imeTextarea: false,
    });
    expect(Object.isFrozen(GHOSTTY_CAPABILITIES)).toBe(true);
  });
});
