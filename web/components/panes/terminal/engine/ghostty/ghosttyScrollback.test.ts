import { describe, expect, it } from "vitest";
import { scrollbackLineBudget } from "./ghosttyScrollback";

describe("scrollbackLineBudget", () => {
  it("passes lines through and turns anything invalid into no scrollback", () => {
    expect(scrollbackLineBudget(20_000)).toBe(20_000);
    expect(scrollbackLineBudget(10.7)).toBe(10);
    for (const invalid of [0, -5, Number.NaN]) expect(scrollbackLineBudget(invalid)).toBe(0);
  });
});
