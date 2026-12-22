import { describe, expect, it } from "vitest";
import { GHOSTTY_BYTES_PER_CELL, scrollbackLinesToBytes } from "./ghosttyScrollback";

describe("scrollbackLinesToBytes", () => {
  it("converts lines to a byte budget using at least 120 columns", () => {
    expect(scrollbackLinesToBytes(1000, 80)).toBe(1000 * 120 * GHOSTTY_BYTES_PER_CELL);
    expect(scrollbackLinesToBytes(1000, 200)).toBe(1000 * 200 * GHOSTTY_BYTES_PER_CELL);
  });

  it("never returns 0 (which means unlimited in libghostty-vt)", () => {
    expect(scrollbackLinesToBytes(0, 100)).toBe(1);
    expect(scrollbackLinesToBytes(-5, 100)).toBe(1);
    expect(scrollbackLinesToBytes(Number.NaN, 100)).toBe(1);
  });
});
