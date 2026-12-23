import { renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AUTO_FIT_CONTENT_DEBOUNCE_MS, AUTO_FIT_PADDING, AUTO_FIT_RESIZE_DEBOUNCE_MS, useAutoFit } from "./useAutoFit";

type Props = { enabled: boolean; contentKey: string; busy?: boolean };

let resizeCallbacks: Array<() => void> = [];

class FakeResizeObserver {
  constructor(private readonly callback: () => void) {
    resizeCallbacks.push(callback);
  }
  observe() {}
  disconnect() {
    resizeCallbacks = resizeCallbacks.filter((cb) => cb !== this.callback);
  }
}

function setup(initial: Props) {
  const fitView = vi.fn(() => Promise.resolve(true));
  const containerRef = { current: document.createElement("div") };
  let busy = initial.busy ?? false;
  const hook = renderHook(
    (props: Props) =>
      useAutoFit({
        enabled: props.enabled,
        flow: { fitView },
        containerRef,
        contentKey: props.contentKey,
        isBusy: () => busy,
      }),
    { initialProps: initial },
  );
  return { fitView, hook, setBusy: (value: boolean) => (busy = value) };
}

beforeEach(() => {
  vi.useFakeTimers();
  resizeCallbacks = [];
  vi.stubGlobal("ResizeObserver", FakeResizeObserver);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("useAutoFit", () => {
  it("关着时内容和尺寸变化都不动镜头", () => {
    const { fitView, hook } = setup({ enabled: false, contentKey: "a" });
    hook.rerender({ enabled: false, contentKey: "b" });
    resizeCallbacks.forEach((cb) => cb());
    vi.advanceTimersByTime(1000);
    expect(fitView).not.toHaveBeenCalled();
  });

  it("打开时立即铺满一次；内容变化去抖后再铺满", () => {
    const { fitView, hook } = setup({ enabled: true, contentKey: "a" });
    vi.advanceTimersByTime(AUTO_FIT_CONTENT_DEBOUNCE_MS);
    expect(fitView).toHaveBeenCalledTimes(1);
    expect(fitView).toHaveBeenCalledWith({ padding: AUTO_FIT_PADDING, duration: 200 });

    hook.rerender({ enabled: true, contentKey: "b" });
    hook.rerender({ enabled: true, contentKey: "c" });
    vi.advanceTimersByTime(AUTO_FIT_CONTENT_DEBOUNCE_MS);
    expect(fitView).toHaveBeenCalledTimes(2);
  });

  it("画布容器尺寸变化（窗口缩放）去抖后铺满", () => {
    const { fitView } = setup({ enabled: true, contentKey: "a" });
    vi.advanceTimersByTime(AUTO_FIT_CONTENT_DEBOUNCE_MS);
    fitView.mockClear();
    resizeCallbacks.forEach((cb) => cb());
    resizeCallbacks.forEach((cb) => cb());
    vi.advanceTimersByTime(AUTO_FIT_RESIZE_DEBOUNCE_MS);
    expect(fitView).toHaveBeenCalledTimes(1);
  });

  it("拖动进行中不适应；松手后内容变化再铺满", () => {
    const { fitView, hook, setBusy } = setup({ enabled: true, contentKey: "a", busy: true });
    hook.rerender({ enabled: true, contentKey: "dragging" });
    vi.advanceTimersByTime(AUTO_FIT_CONTENT_DEBOUNCE_MS);
    expect(fitView).not.toHaveBeenCalled();
    setBusy(false);
    hook.rerender({ enabled: true, contentKey: "dropped" });
    vi.advanceTimersByTime(AUTO_FIT_CONTENT_DEBOUNCE_MS);
    expect(fitView).toHaveBeenCalledTimes(1);
  });

  it("关掉后不再监听尺寸变化", () => {
    const { fitView, hook } = setup({ enabled: true, contentKey: "a" });
    vi.advanceTimersByTime(AUTO_FIT_CONTENT_DEBOUNCE_MS);
    fitView.mockClear();
    hook.rerender({ enabled: false, contentKey: "a" });
    expect(resizeCallbacks).toHaveLength(0);
    vi.advanceTimersByTime(1000);
    expect(fitView).not.toHaveBeenCalled();
  });
});
