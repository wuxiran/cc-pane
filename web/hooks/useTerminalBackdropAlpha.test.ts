import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { usePluginRuntimeStore } from "@/plugins/usePluginRuntimeStore";
import { useWallpaperStore } from "@/stores/useWallpaperStore";
import type { WallpaperSettings } from "@/types";
import { useTerminalBackdropAlpha } from "./useTerminalBackdropAlpha";

const image = (terminalOpacity: number) => ({ kind: "image", terminalOpacity }) as unknown as WallpaperSettings;

describe("useTerminalBackdropAlpha", () => {
  afterEach(() => {
    useWallpaperStore.setState({ resolved: null, assetUrl: null });
    usePluginRuntimeStore.setState({ backdrops: {} });
  });

  it("is opaque without any wallpaper or plugin backdrop", () => {
    const { result } = renderHook(() => useTerminalBackdropAlpha());
    expect(result.current).toBe(1);
  });

  it("follows a plugin backdrop's terminalOpacity", () => {
    const { result } = renderHook(() => useTerminalBackdropAlpha());
    act(() => usePluginRuntimeStore.setState({ backdrops: { "live-wallpaper": { glassBlur: 8, terminalOpacity: 0.4 } } }));
    expect(result.current).toBe(0.4);
    act(() => usePluginRuntimeStore.setState({ backdrops: {} }));
    expect(result.current).toBe(1);
  });

  it("prefers the built-in static wallpaper when both are active", () => {
    usePluginRuntimeStore.setState({ backdrops: { "live-wallpaper": { glassBlur: 8, terminalOpacity: 0.4 } } });
    useWallpaperStore.setState({ resolved: image(0.7), assetUrl: "asset://w.png" });
    const { result } = renderHook(() => useTerminalBackdropAlpha());
    expect(result.current).toBe(0.7);
  });
});
