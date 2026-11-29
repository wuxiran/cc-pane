import { describe, expect, it } from "vitest";
import { isValidProviderContextWindowTokens } from "./provider";

describe("isValidProviderContextWindowTokens", () => {
  it.each([
    [undefined, true],
    [null, true],
    [999, false],
    [1_000, true],
    [10_000_000, true],
    [10_000_001, false],
    [10_000.5, false],
    [Number.NaN, false],
    [Number.POSITIVE_INFINITY, false],
    [Number.NEGATIVE_INFINITY, false],
  ])("validates %s", (value, expected) => {
    expect(isValidProviderContextWindowTokens(value)).toBe(expected);
  });
});
