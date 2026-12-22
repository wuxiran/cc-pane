import { describe, expect, it, vi } from "vitest";
import { XtermEngine, XTERM_ENGINE_CAPABILITIES } from "./XtermEngine";
import type { XtermRuntime } from "./xtermRuntime";
import type { TerminalEngineCreateOptions } from "../types";

vi.mock("./terminalTuiWheelMultiplier", () => ({ attachTerminalTuiWheelMultiplier: vi.fn() }));
vi.mock("./terminalImageAddon", () => ({ attachTerminalImageAddon: vi.fn(async () => null) }));

const events: string[] = [];

class FakeTerminal {
  options: Record<string, unknown>;
  unicode = { activeVersion: "6" };
  parser = {
    registerCsiHandler: vi.fn(() => ({ dispose: vi.fn() })),
    registerOscHandler: vi.fn(() => ({ dispose: vi.fn() })),
  };
  buffer = { active: { type: "normal" } };
  _core = { coreMouseService: { activeEncoding: "SGR" } };
  constructor(options: Record<string, unknown>) {
    this.options = options;
    events.push("terminal.new");
  }
  loadAddon = vi.fn((addon: { name: string }) => events.push(`load.${addon.name}`));
  open = vi.fn(() => events.push("open"));
  onData = vi.fn(() => ({ dispose: vi.fn() }));
  write = vi.fn();
  dispose = vi.fn(() => events.push("terminal.dispose"));
}

class FakeFit {
  name = "fit";
  fit = vi.fn();
  proposeDimensions = vi.fn(() => ({ cols: 80, rows: 24 }));
  dispose = vi.fn(() => {
    events.push("fit.dispose");
    throw new Error("already detached");
  });
}
class FakeSerialize {
  name = "serialize";
  serialize = vi.fn(() => "VT");
}
class FakeUnicode11 {
  name = "unicode11";
}

function makeEngine(overrides: Partial<TerminalEngineCreateOptions> = {}) {
  events.length = 0;
  const createTerminalRendererController = vi.fn(() => ({ configure: vi.fn() }));
  const runtime = {
    Terminal: FakeTerminal,
    FitAddon: FakeFit,
    SerializeAddon: FakeSerialize,
    Unicode11Addon: FakeUnicode11,
    createTerminalRendererController,
  } as unknown as XtermRuntime;
  const engine = new XtermEngine(runtime, {
    fontSize: 14,
    fontFamily: "Mono",
    cursorStyle: "bar",
    cursorBlink: true,
    scrollback: 5000,
    theme: { background: "#000" } as never,
    minimumContrastRatio: 4.5,
    ...overrides,
  });
  return { engine, raw: engine.raw as unknown as FakeTerminal, createTerminalRendererController };
}

describe("XtermEngine", () => {
  it("keeps the pre-refactor constructor options and fit → serialize load order", () => {
    const linkHandler = { activate: vi.fn() };
    const { raw } = makeEngine({ osc8LinkHandler: linkHandler });
    expect(raw.options).toMatchObject({
      allowProposedApi: true,
      allowTransparency: true,
      cursorBlink: true,
      cursorStyle: "bar",
      fastScrollSensitivity: 5,
      fontSize: 14,
      minimumContrastRatio: 4.5,
      rescaleOverlappingGlyphs: true,
      smoothScrollDuration: 0,
      scrollback: 5000,
      fontFamily: "Mono",
      linkHandler,
    });
    // 非 Windows：不带 windowsPty（即便传了 build 号）。
    expect(raw.options).not.toHaveProperty("windowsPty");
    expect(events).toEqual(["terminal.new", "load.fit", "load.serialize"]);
  });

  it("loads Unicode 11 on demand and switches the active width table", () => {
    const { engine, raw } = makeEngine();
    engine.enableUnicode11();
    expect(events[events.length - 1]).toBe("load.unicode11");
    expect(raw.unicode.activeVersion).toBe("11");
  });

  it("routes neutral parser hooks to xterm's parser registrations", () => {
    const { engine, raw } = makeEngine();
    const csi = () => true;
    const osc = () => true;
    engine.onCsi({ prefix: "?", final: "n" }, csi);
    engine.onOsc(11, osc);
    expect(raw.parser.registerCsiHandler).toHaveBeenCalledWith({ prefix: "?", final: "n" }, csi);
    expect(raw.parser.registerOscHandler).toHaveBeenCalledWith(11, osc);
  });

  it("snapshots serialize output plus the mouse wire encoding xterm omits", () => {
    const { engine } = makeEngine();
    expect(engine.snapshot()).toBe("VT\x1b[?1006h");
  });

  it("hands the raw terminal to the renderer controller factory", () => {
    const { engine, raw, createTerminalRendererController } = makeEngine();
    const logger = vi.fn();
    const onRendererChanged = vi.fn();
    engine.createRendererController({ logger, onRendererChanged });
    expect(createTerminalRendererController).toHaveBeenCalledWith({ term: raw, logger, onRendererChanged });
  });

  it("exposes the FitAddon itself as the fitter and keeps onData bound", () => {
    const { engine, raw } = makeEngine();
    expect(engine.fitter.proposeDimensions()).toEqual({ cols: 80, rows: 24 });
    const { onData } = engine;
    const listener = vi.fn();
    onData(listener);
    expect(raw.onData).toHaveBeenCalledWith(listener);
  });

  it("disposes the fit addon before the terminal and swallows detach errors", () => {
    const { engine } = makeEngine();
    events.length = 0;
    expect(() => engine.dispose()).not.toThrow();
    expect(events).toEqual(["fit.dispose", "terminal.dispose"]);
  });

  it("declares search as unsupported and everything else xterm provides", () => {
    expect(XTERM_ENGINE_CAPABILITIES.search).toBe(false);
    expect(XTERM_ENGINE_CAPABILITIES.serialize).toBe(true);
    expect(XTERM_ENGINE_CAPABILITIES.gpuRenderer).toBe(true);
    expect(Object.isFrozen(XTERM_ENGINE_CAPABILITIES)).toBe(true);
  });
});
