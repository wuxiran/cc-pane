import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import WallpaperPreview from "./WallpaperPreview";
import type { WallpaperSettings } from "@/types";

function wallpaper(overrides: Partial<WallpaperSettings> = {}): WallpaperSettings {
  return {
    enabled: true,
    kind: "image",
    file: "wallpaper.png",
    fit: "cover",
    opacity: 1,
    blur: 0,
    dim: 0.35,
    terminalOpacity: 0.85,
    glassBlur: 0,
    ...overrides,
  };
}

describe("WallpaperPreview", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("renders the selected image with the current visual settings", () => {
    render(
      <WallpaperPreview
        wallpaper={wallpaper({
          fit: "contain",
          opacity: 0.6,
          blur: 8,
          dim: 0.45,
          terminalOpacity: 0.4,
          glassBlur: 6,
        })}
        assetUrl="asset://wallpaper.png"
        label="Preview"
      />,
    );

    expect(screen.getByTestId("wallpaper-preview")).toHaveAttribute("data-active", "true");
    expect(screen.getByTestId("wallpaper-preview-image")).toHaveStyle({
      backgroundImage: 'url("asset://wallpaper.png")',
      backgroundSize: "contain",
      opacity: "0.6",
    });
    expect(screen.getByTestId("wallpaper-preview-media-frame")).toHaveStyle({
      filter: "blur(8px)",
      transform: "scale(1.06)",
    });
    expect(screen.getByTestId("wallpaper-preview-dim")).toHaveStyle({ opacity: "0.45" });
    expect(screen.getByTestId("wallpaper-preview-terminal")).toHaveAttribute(
      "data-terminal-opacity",
      "0.4",
    );
    expect(screen.getByTestId("wallpaper-preview-terminal")).toHaveStyle({
      backdropFilter: "blur(6px)",
    });
  });

  it("legacy video wallpapers (moved to the live-wallpaper plugin) render no media", () => {
    render(
      <WallpaperPreview
        wallpaper={wallpaper({ kind: "video" as never, file: "clip.mp4" })}
        assetUrl="asset://clip.mp4"
        label="Preview"
      />,
    );
    expect(screen.getByTestId("wallpaper-preview")).toHaveAttribute("data-active", "false");
    expect(document.querySelector("video")).toBeNull();
  });

  it("falls back to an opaque terminal preview while wallpaper is disabled", () => {
    render(
      <WallpaperPreview
        wallpaper={wallpaper({ enabled: false, terminalOpacity: 0.2 })}
        assetUrl="asset://wallpaper.png"
        label="Preview"
      />,
    );

    expect(screen.getByTestId("wallpaper-preview")).toHaveAttribute("data-active", "false");
    expect(screen.queryByTestId("wallpaper-preview-image")).not.toBeInTheDocument();
    expect(screen.getByTestId("wallpaper-preview-terminal")).toHaveAttribute(
      "data-terminal-opacity",
      "1",
    );
  });
});
