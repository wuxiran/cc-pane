import { afterEach, describe, expect, it, vi } from "vitest";

const toastError = vi.hoisted(() => vi.fn());
vi.mock("@/components/ui/toast", () => ({ toast: { error: toastError } }));
const settings = vi.hoisted(() => ({ terminal: { terminalEngine: "ghostty" as string | undefined } }));
vi.mock("@/stores", () => ({ useSettingsStore: { getState: () => ({ settings }) } }));
const loadPreferred = vi.hoisted(() => vi.fn());
vi.mock("./engine", () => ({ loadPreferredTerminalEngineFactory: loadPreferred }));

import { loadTerminalEngineForNewTerminal, resetTerminalEngineFallbackNotice } from "./terminalEngineSelection";

const t = ((key: string, options?: Record<string, unknown>) => `${key}:${JSON.stringify(options)}`) as never;

afterEach(() => {
  toastError.mockReset();
  loadPreferred.mockReset();
  resetTerminalEngineFallbackNotice();
});

describe("loadTerminalEngineForNewTerminal", () => {
  it("passes the persisted engine setting to the registry", async () => {
    loadPreferred.mockResolvedValue({ kind: "ghostty" });
    await loadTerminalEngineForNewTerminal(t, () => {});
    expect(loadPreferred).toHaveBeenCalledWith("ghostty", expect.any(Function));
  });

  it("shows one visible notice per session when the experimental engine falls back", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const debugLog = vi.fn();
    loadPreferred.mockImplementation(async (_kind: string, onFallback: (kind: string, error: unknown) => void) => {
      onFallback("ghostty", new Error("boom"));
      return { kind: "xterm" };
    });
    await loadTerminalEngineForNewTerminal(t, debugLog);
    await loadTerminalEngineForNewTerminal(t, debugLog);
    expect(toastError).toHaveBeenCalledTimes(1);
    expect(toastError.mock.calls[0][0]).toContain("terminalEngineFallback");
    expect(debugLog).toHaveBeenCalledWith("engine.fallback", { kind: "ghostty", error: "boom" });
    warn.mockRestore();
  });
});
