import { describe, expect, it } from "vitest";
import { chunkString, formatBenchTable, frameStats, percentile } from "./terminalEngineBench";
import { seededRandom, throughputFixture, tuiRedrawFixture, unicodeWidthFixture } from "./terminalEngineFixtures";

describe("terminalEngineBench helpers", () => {
  it("computes percentiles and frame stats from unordered timestamps", () => {
    expect(percentile([1, 2, 3, 4], 50)).toBe(2);
    expect(percentile([], 95)).toBe(0);
    expect(frameStats([16, 0, 33, 233])).toEqual({ frames: 3, p50: 17, p95: 200, max: 200 });
  });

  it("chunks strings", () => {
    expect(chunkString("abcde", 2)).toEqual(["ab", "cd", "e"]);
  });

  it("formats a markdown table", () => {
    const table = formatBenchTable([
      {
        engine: "ghostty",
        fixture: "tui",
        bytes: 1048576,
        totalMs: 10,
        mbPerSec: 100,
        frame: { frames: 1, p50: 1, p95: 1, max: 1 },
        jsHeapDeltaMb: null,
        extraMemoryMb: 7,
      },
    ]);
    expect(table.split("\n")[2]).toBe("| ghostty | tui | 1 | 10 | 100 | 1 | 1 | 1 | 1 | n/a | 7 |");
  });
});

describe("terminalEngineFixtures", () => {
  it("is deterministic", () => {
    expect(seededRandom(7)()).toBe(seededRandom(7)());
    expect(throughputFixture(10_000)).toBe(throughputFixture(10_000));
  });

  it("produces roughly the requested size", () => {
    const data = throughputFixture(50_000);
    expect(data.length).toBeGreaterThanOrEqual(50_000);
    expect(data.length).toBeLessThan(51_000);
  });

  it("wraps TUI frames in the alternate screen", () => {
    const data = tuiRedrawFixture(2);
    expect(data.startsWith("\x1b[?1049h")).toBe(true);
    expect(data.endsWith("\x1b[?1049l")).toBe(true);
  });

  it("emits one line per unicode sample", () => {
    expect(unicodeWidthFixture().split("\r\n").filter(Boolean)).toHaveLength(13);
  });
});
