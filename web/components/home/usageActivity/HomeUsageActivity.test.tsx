import i18n from "@/i18n";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { usageStatsService } from "@/services/usageStatsService";
import { useUsageActivityStore } from "@/stores";
import type { UsageActivityDay, UsageActivityResult } from "@/types/usageStats";
import { addDays } from "./usageActivityMath";
import HomeUsageActivity from "./HomeUsageActivity";

vi.mock("recharts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("recharts")>();
  return { ...actual, ResponsiveContainer: () => <div data-testid="chart-container" /> };
});

vi.mock("@/utils", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/utils")>();
  return { ...actual, waitForTauri: vi.fn(async () => true) };
});

const TODAY = "2026-12-05";

function fixture(): UsageActivityResult {
  const active: Record<string, Partial<UsageActivityDay>> = {
    "2026-12-03": { tokens: 1_000_000, turns: 10 },
    "2026-12-04": { tokens: 6_730_000_000, turns: 304 },
    "2026-12-05": { tokens: 20_000, turns: 1 },
    "2026-11-01": { tokens: 5, turns: 1 },
  };
  const days = Array.from({ length: 371 }, (_, index) => {
    const date = addDays(TODAY, index - 370);
    return { date, tokens: 0, turns: 0, ...active[date] };
  });
  return {
    days,
    models: [
      { date: "2026-12-04", model: "gpt-6.2-astra", tokens: 6_000_000_000 },
      { date: "2026-12-04", model: "claude-opus-4-5", tokens: 730_000_000 },
    ],
    sessionCount: 42,
    longestSession: {
      cliTool: "claude",
      startedAtMs: 0,
      endedAtMs: ((3 * 24 + 10) * 60 + 10) * 60_000,
      durationMs: ((3 * 24 + 10) * 60 + 10) * 60_000,
    },
    workspaces: ["_global", "main"],
  };
}

function resetStore() {
  useUsageActivityStore.setState({ workspaceFilter: null, data: null, loading: false, refreshing: false, error: null });
}

describe("HomeUsageActivity", () => {
  beforeAll(async () => {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    await i18n.changeLanguage("zh-CN");
  });

  afterAll(async () => {
    await i18n.changeLanguage("en");
  });

  beforeEach(() => {
    vi.restoreAllMocks();
    resetStore();
  });

  it("shows a skeleton while the first load is pending", async () => {
    vi.spyOn(usageStatsService, "queryActivity").mockReturnValue(new Promise(() => undefined));
    render(<HomeUsageActivity />);
    expect(screen.getByTestId("usage-activity-skeleton")).toBeInTheDocument();
    await waitFor(() => expect(usageStatsService.queryActivity).toHaveBeenCalledWith(371, 30, null));
  });

  it("renders the stat strip, heatmap and model legend from fixture data", async () => {
    vi.spyOn(usageStatsService, "queryActivity").mockResolvedValue(fixture());
    render(<HomeUsageActivity />);

    const stats = await screen.findByTestId("usage-activity-stats");
    const stat = (key: string) => within(stats).getByText((_, el) => el?.getAttribute("data-stat") === key && el.tagName === "DIV");
    expect(stat("peakTokens")).toHaveTextContent("67.3 亿");
    expect(stat("peakTokens")).toHaveTextContent("峰值 Token 数");
    expect(stat("longestSession")).toHaveTextContent("3 天 10 小时 10 分钟");
    expect(stat("currentStreak")).toHaveTextContent("3 天");
    expect(stat("longestStreak")).toHaveTextContent("3 天");
    expect(stat("sessions")).toHaveTextContent("42");
    expect(stat("turns")).toHaveTextContent("316");

    const heatmap = screen.getByTestId("usage-activity-heatmap");
    expect(heatmap.querySelector('[data-date="2026-12-04"]')).toHaveAttribute("data-level", "4");
    expect(heatmap.querySelector('[data-date="2026-12-02"]')).toHaveAttribute("data-level", "0");

    fireEvent.mouseEnter(heatmap.querySelector('[data-date="2026-12-04"]')!);
    const tooltip = screen.getByTestId("usage-activity-tooltip");
    expect(tooltip).toHaveTextContent("2026年12月4日");
    expect(tooltip).toHaveTextContent("67.3 亿 tokens · 304 轮消息");

    // 模型图例懒加载，CI 慢机上首次渲染可能超过默认 1s
    expect(await screen.findByText("gpt-6.2-astra", undefined, { timeout: 5000 })).toBeInTheDocument();
    expect(screen.getByText("claude-opus-4-5")).toBeInTheDocument();
  });

  it("switches the heatmap to cumulative and weekly views", async () => {
    vi.spyOn(usageStatsService, "queryActivity").mockResolvedValue(fixture());
    render(<HomeUsageActivity />);
    const heatmap = await screen.findByTestId("usage-activity-heatmap");

    fireEvent.click(within(heatmap).getByRole("tab", { name: "累计" }));
    fireEvent.mouseEnter(heatmap.querySelector(`[data-date="${TODAY}"]`)!);
    expect(screen.getByTestId("usage-activity-tooltip")).toHaveTextContent("截至 2026年12月5日");
    expect(screen.getByTestId("usage-activity-tooltip")).toHaveTextContent("316 轮消息");

    fireEvent.click(within(heatmap).getByRole("tab", { name: "每周" }));
    fireEvent.mouseEnter(heatmap.querySelector('[data-date="2026-12-01"]')!);
    expect(screen.getByTestId("usage-activity-tooltip")).toHaveTextContent("315 轮消息");
  });

  it("shows an error when the first load fails", async () => {
    vi.spyOn(usageStatsService, "queryActivity").mockRejectedValue(new Error("boom"));
    render(<HomeUsageActivity />);
    expect(await screen.findByRole("alert")).toHaveTextContent("boom");
  });

  it("refresh rescans then reloads", async () => {
    const query = vi.spyOn(usageStatsService, "queryActivity").mockResolvedValue(fixture());
    const rescan = vi.spyOn(usageStatsService, "refreshUsage").mockResolvedValue(undefined);
    render(<HomeUsageActivity />);
    await screen.findByTestId("usage-activity-stats");
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "刷新用量统计" }));
    });
    expect(rescan).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(query).toHaveBeenCalledTimes(2));
  });
});
