import { describe, expect, it } from "vitest";
import {
  CONTEXT_WINDOW_PRESETS,
  findContextWindowPreset,
} from "./contextWindowPresets";
import {
  MAX_PROVIDER_CONTEXT_WINDOW_TOKENS,
  MIN_PROVIDER_CONTEXT_WINDOW_TOKENS,
} from "@/types/provider";

describe("CONTEXT_WINDOW_PRESETS", () => {
  it("presets are sorted ascending, unique, and within provider limits", () => {
    const tokens = CONTEXT_WINDOW_PRESETS.map((p) => p.tokens);
    const sorted = [...tokens].sort((a, b) => a - b);
    expect(tokens).toEqual(sorted);

    const seen = new Set<number>();
    for (const preset of CONTEXT_WINDOW_PRESETS) {
      expect(preset.tokens).toBeGreaterThanOrEqual(MIN_PROVIDER_CONTEXT_WINDOW_TOKENS);
      expect(preset.tokens).toBeLessThanOrEqual(MAX_PROVIDER_CONTEXT_WINDOW_TOKENS);
      expect(seen.has(preset.tokens)).toBe(false);
      seen.add(preset.tokens);
    }
  });

  it("includes both 1M and 2M long-context extremes", () => {
    expect(findContextWindowPreset(1_000_000)).toBeDefined();
    expect(findContextWindowPreset(2_000_000)).toBeDefined();
  });
});

describe("findContextWindowPreset", () => {
  it("returns the matching preset for a known value", () => {
    const preset = findContextWindowPreset(200_000);
    expect(preset?.tokens).toBe(200_000);
  });

  it.each([null, undefined, 123_456])("returns undefined for %s (no matching preset)", (value) => {
    expect(findContextWindowPreset(value)).toBeUndefined();
  });
});
