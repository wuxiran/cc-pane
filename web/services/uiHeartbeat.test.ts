import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const runtime = vi.hoisted(() => ({ invoke: vi.fn(), isTauri: vi.fn(() => true) }));
vi.mock("./runtime", () => ({ invokeIfTauri: runtime.invoke, isTauriRuntime: runtime.isTauri }));
import { startUiHeartbeat } from "./uiHeartbeat";

const beats = () => runtime.invoke.mock.calls.map(([, args]) => args.visible);
let hidden = false;
beforeEach(() => {
  vi.useFakeTimers();
  hidden = false;
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  runtime.invoke.mockResolvedValue(undefined);
});
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); vi.clearAllMocks(); });

describe("ui heartbeat", () => {
  it("beats while visible, reports hiding once, and resumes when shown", async () => {
    const stop = startUiHeartbeat();
    await vi.advanceTimersByTimeAsync(4_000);
    expect(beats()).toEqual([true, true, true]);
    hidden = true;
    document.dispatchEvent(new Event("visibilitychange"));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(beats()).toEqual([true, true, true, false]);
    hidden = false;
    document.dispatchEvent(new Event("visibilitychange"));
    expect(beats().slice(-1)[0]).toBe(true);
    stop();
    expect(beats().slice(-1)[0]).toBe(false);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("pauses while the page is being unloaded", () => {
    const stop = startUiHeartbeat();
    window.dispatchEvent(new Event("pagehide"));
    expect(beats()).toEqual([true, false]);
    stop();
  });

  it("keeps one call in flight and survives failures", async () => {
    let fail!: (reason: Error) => void;
    runtime.invoke.mockReturnValueOnce(new Promise((_, reject) => { fail = reject; }));
    const stop = startUiHeartbeat();
    await vi.advanceTimersByTimeAsync(20_000);
    expect(beats()).toEqual([true]);
    fail(new Error("desktop unavailable"));
    await vi.advanceTimersByTimeAsync(2_000);
    expect(beats()).toEqual([true, true]);
    stop();
  });

  it("does nothing outside the desktop app", () => {
    runtime.isTauri.mockReturnValueOnce(false);
    startUiHeartbeat()();
    expect(runtime.invoke).not.toHaveBeenCalled();
  });
});
