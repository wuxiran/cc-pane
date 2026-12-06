import { describe, expect, it } from "vitest";
import type { UsageActivityDay, UsageModelDayPoint } from "@/types/usageStats";
import {
  addDays,
  buildHeatmap,
  buildModelSeries,
  computeStreaks,
  formatCompactNumber,
  formatLongDate,
  OTHER_MODELS_KEY,
  splitDuration,
  summarize,
} from "./usageActivityMath";

function series(end: string, length: number, active: Record<string, Partial<UsageActivityDay>> = {}): UsageActivityDay[] {
  return Array.from({ length }, (_, index) => {
    const date = addDays(end, index - (length - 1));
    return { date, tokens: 0, turns: 0, ...active[date] };
  });
}

describe("computeStreaks", () => {
  it("counts the current streak back from today", () => {
    const days = series("2026-12-05", 10, {
      "2026-12-03": { tokens: 1 },
      "2026-12-04": { turns: 2 },
      "2026-12-05": { tokens: 5 },
    });
    expect(computeStreaks(days, "2026-12-05")).toEqual({ current: 3, longest: 3 });
  });

  it("keeps the streak alive through yesterday when today is still empty", () => {
    const days = series("2026-12-05", 10, {
      "2026-12-03": { tokens: 1 },
      "2026-12-04": { tokens: 1 },
    });
    expect(computeStreaks(days, "2026-12-05").current).toBe(2);
  });

  it("resets when both today and yesterday are empty, and tracks the longest run", () => {
    const days = series("2026-12-05", 20, {
      "2026-11-20": { tokens: 1 },
      "2026-11-21": { tokens: 1 },
      "2026-11-22": { tokens: 1 },
      "2026-11-23": { tokens: 1 },
      "2026-12-01": { turns: 1 },
      "2026-12-02": { tokens: 1 },
    });
    expect(computeStreaks(days, "2026-12-05")).toEqual({ current: 0, longest: 4 });
  });

  it("counts a day with turns but no tokens as active, across a month boundary", () => {
    const days = series("2026-12-01", 5, {
      "2026-11-30": { turns: 1 },
      "2026-12-01": { turns: 3 },
    });
    expect(computeStreaks(days, "2026-12-01")).toEqual({ current: 2, longest: 2 });
  });
});

describe("summarize", () => {
  it("totals tokens / turns and finds the peak day", () => {
    const days = series("2026-12-05", 3, {
      "2026-12-04": { tokens: 900, turns: 4 },
      "2026-12-05": { tokens: 100, turns: 1 },
    });
    const summary = summarize(days);
    expect(summary.totalTokens).toBe(1000);
    expect(summary.totalTurns).toBe(5);
    expect(summary.peak?.date).toBe("2026-12-04");
    expect(summary.activeDays).toBe(2);
    expect(summarize(series("2026-12-05", 3)).peak).toBeNull();
  });
});

describe("buildHeatmap", () => {
  // 2026-12-05 是周六
  const today = "2026-12-05";
  const days = series(today, 371, {
    "2026-11-30": { tokens: 10, turns: 1 },
    "2026-12-01": { tokens: 30, turns: 2 },
    "2026-12-05": { tokens: 100, turns: 3 },
    "2026-11-24": { turns: 1 },
  });

  it("lays out 53 week columns ending in the current week (Monday start)", () => {
    const grid = buildHeatmap(days, today, "daily", 1);
    expect(grid.weeks).toHaveLength(53);
    const lastWeek = grid.weeks[52];
    expect(lastWeek[0].date).toBe("2026-11-30");
    expect(lastWeek[5].date).toBe(today);
    expect(lastWeek[6].outside).toBe(true);
    expect(grid.weeks.every((week) => week.length === 7)).toBe(true);
  });

  it("uses a Sunday start for en", () => {
    const grid = buildHeatmap(days, today, "daily", 0);
    expect(grid.weeks[52][0].date).toBe("2026-11-29");
    expect(grid.weeks[52][6].date).toBe(today);
  });

  it("gives empty days level 0, turn-only days level 1 and the peak level 4", () => {
    const cells = new Map(buildHeatmap(days, today, "daily", 1).weeks.flat().map((cell) => [cell.date, cell]));
    expect(cells.get("2026-12-02")?.level).toBe(0);
    expect(cells.get("2026-11-24")?.level).toBe(1);
    expect(cells.get(today)?.level).toBe(4);
    expect(cells.get("2026-11-30")!.level).toBeLessThan(cells.get(today)!.level);
  });

  it("weekly mode colours every day of a week by the week total", () => {
    const grid = buildHeatmap(days, today, "weekly", 1);
    const lastWeek = grid.weeks[52].filter((cell) => !cell.outside);
    expect(new Set(lastWeek.map((cell) => cell.value))).toEqual(new Set([140]));
    expect(lastWeek[0].valueTurns).toBe(6);
    expect(lastWeek[0].weekStart).toBe("2026-11-30");
    expect(lastWeek[0].weekEnd).toBe("2026-12-06");
  });

  it("cumulative mode is a running total that never decreases", () => {
    const cells = buildHeatmap(days, today, "cumulative", 1).weeks.flat().filter((cell) => !cell.outside);
    const values = cells.map((cell) => cell.value);
    expect(values).toEqual([...values].sort((a, b) => a - b));
    expect(cells[cells.length - 1].value).toBe(140);
    expect(cells[cells.length - 1].valueTurns).toBe(7);
    expect(cells[cells.length - 1].level).toBe(4);
  });

  it("puts month labels on the column holding the 1st, without crowding the first column", () => {
    const grid = buildHeatmap(days, today, "daily", 1);
    const december = grid.months.find((month) => month.date === "2026-12-01");
    expect(december?.column).toBe(52);
    for (let i = 1; i < grid.months.length; i += 1) {
      expect(grid.months[i].column - grid.months[i - 1].column).toBeGreaterThanOrEqual(3);
    }
  });
});

describe("buildModelSeries", () => {
  const points: UsageModelDayPoint[] = [
    { date: "2026-12-05", model: "gpt-6.2-astra", tokens: 500 },
    { date: "2026-12-04", model: "claude-opus-4-5", tokens: 300 },
    { date: "2026-12-05", model: "claude-opus-4-5", tokens: 100 },
    { date: "2026-12-05", model: "tiny-a", tokens: 3 },
    { date: "2026-12-05", model: "tiny-b", tokens: 2 },
    // 7 日窗口之外
    { date: "2026-11-01", model: "old-model", tokens: 9999 },
  ];

  it("fills every day of the window and ranks models by total", () => {
    const result = buildModelSeries(points, "2026-12-05", 7);
    expect(result.dates).toHaveLength(7);
    expect(result.dates[0]).toBe("2026-11-29");
    expect(result.models).toEqual(["gpt-6.2-astra", "claude-opus-4-5", "tiny-a", "tiny-b"]);
    expect(result.rows[6]).toMatchObject({ date: "2026-12-05", "gpt-6.2-astra": 500, "claude-opus-4-5": 100 });
    expect(result.rows[0]).toMatchObject({ "gpt-6.2-astra": 0 });
  });

  it("folds models beyond the limit into the other bucket", () => {
    const result = buildModelSeries(points, "2026-12-05", 7, 2);
    expect(result.models).toEqual(["gpt-6.2-astra", "claude-opus-4-5", OTHER_MODELS_KEY]);
    expect(result.rows[6][OTHER_MODELS_KEY]).toBe(5);
  });
});

describe("number and date formatting", () => {
  it("uses wan / yi units in zh-CN", () => {
    expect(formatCompactNumber(6_730_000_000, "zh-CN")).toBe("67.3 亿");
    expect(formatCompactNumber(12_345, "zh-CN")).toBe("1.2 万");
    expect(formatCompactNumber(999, "zh-CN")).toBe("999");
  });

  it("uses K / M / B in en", () => {
    expect(formatCompactNumber(6_730_000_000, "en")).toBe("6.7B");
    expect(formatCompactNumber(12_345, "en")).toBe("12.3K");
    expect(formatCompactNumber(2_500_000, "en")).toBe("2.5M");
  });

  it("formats tooltip dates per locale", () => {
    expect(formatLongDate("2026-12-05", "zh-CN")).toBe("2026年12月5日");
    expect(formatLongDate("2026-12-05", "en")).toBe("December 5, 2026");
  });

  it("splits durations into days / hours / minutes", () => {
    expect(splitDuration(((3 * 24 + 10) * 60 + 10) * 60_000 + 59_000)).toEqual({ days: 3, hours: 10, minutes: 10 });
    expect(splitDuration(-5)).toEqual({ days: 0, hours: 0, minutes: 0 });
  });
});
