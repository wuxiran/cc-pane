import { afterEach, describe, expect, it, vi } from "vitest";

const ghosttyLoad = vi.hoisted(() => vi.fn());
vi.mock("./ghostty/ghosttyEngineFactory", () => ({ loadGhosttyEngineFactory: ghosttyLoad }));
const availability = vi.hoisted(() => ({ GHOSTTY_ENGINE_ENABLED: true }));
vi.mock("./engineAvailability", () => availability);
const xtermFactory = vi.hoisted(() => ({ kind: "xterm", capabilities: {}, create: vi.fn() }));
vi.mock("./xterm/xtermRuntime", () => ({ loadXtermRuntime: vi.fn(async () => xtermFactory) }));

import { isTerminalEngineKind, loadPreferredTerminalEngineFactory, loadTerminalEngineFactory } from "./index";

afterEach(() => {
  ghosttyLoad.mockReset();
  availability.GHOSTTY_ENGINE_ENABLED = true;
});

describe("terminal engine registry", () => {
  it("knows both engine kinds", () => {
    expect(isTerminalEngineKind("xterm")).toBe(true);
    expect(isTerminalEngineKind("ghostty")).toBe(true);
    expect(isTerminalEngineKind("kitty")).toBe(false);
    expect(isTerminalEngineKind(undefined)).toBe(false);
  });

  it("loads ghostty lazily through its own loader", async () => {
    const ghosttyFactory = { kind: "ghostty" };
    ghosttyLoad.mockResolvedValue(ghosttyFactory);
    await expect(loadTerminalEngineFactory("ghostty")).resolves.toBe(ghosttyFactory);
  });

  it("uses xterm for default, missing and unknown settings without touching ghostty", async () => {
    const onFallback = vi.fn();
    for (const preferred of ["xterm", undefined, "bogus"]) {
      await expect(loadPreferredTerminalEngineFactory(preferred, onFallback)).resolves.toBe(xtermFactory);
    }
    expect(ghosttyLoad).not.toHaveBeenCalled();
    expect(onFallback).not.toHaveBeenCalled();
  });

  it("falls back to xterm and reports when ghostty fails to load", async () => {
    const error = new Error("wasm blocked");
    ghosttyLoad.mockRejectedValue(error);
    const onFallback = vi.fn();
    await expect(loadPreferredTerminalEngineFactory("ghostty", onFallback)).resolves.toBe(xtermFactory);
    expect(onFallback).toHaveBeenCalledWith("ghostty", error);
  });

  it("uses xterm silently for a saved ghostty choice while the engine is switched off", async () => {
    availability.GHOSTTY_ENGINE_ENABLED = false;
    const onFallback = vi.fn();
    await expect(loadPreferredTerminalEngineFactory("ghostty", onFallback)).resolves.toBe(xtermFactory);
    expect(ghosttyLoad).not.toHaveBeenCalled();
    expect(onFallback).not.toHaveBeenCalled();
  });
});
