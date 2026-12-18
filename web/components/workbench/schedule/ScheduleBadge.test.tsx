import { beforeAll, describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import i18n from "@/i18n";
import type { ThreadSchedule } from "@/types/workbenchSchedule";
import { ScheduleBadge } from "./ScheduleBadge";

const NOW = new Date(2026, 11, 17, 9, 0).getTime();

function schedule(overrides: Partial<ThreadSchedule> = {}): ThreadSchedule {
  return {
    id: "ws-1",
    taskId: "wt-1",
    rule: { kind: "interval", every: 30, unit: "minutes", days: [1, 2, 3, 4, 5] },
    options: { window: { start: "09:00", end: "18:00" } },
    prompt: null,
    enabled: true,
    nextRunAt: new Date(2026, 11, 17, 10, 30).toISOString(),
    runCount: 0,
    queuedFor: null,
    anchorAt: "",
    lastRunAt: null,
    createdAt: "",
    updatedAt: "",
    summary: "",
    recentRuns: [],
    ...overrides,
  };
}

describe("ScheduleBadge", () => {
  beforeAll(async () => {
    await i18n.changeLanguage("zh-CN");
  });

  it("显示下次时间，悬停看到规则摘要", () => {
    render(<ScheduleBadge schedules={[schedule()]} now={NOW} />);
    const badge = screen.getByTestId("workbench-card-schedule");
    expect(badge.textContent).toBe("下次 10:30");
    expect(badge.getAttribute("title")).toBe("定时：工作日 每 30 分钟 · 09:00–18:00");
    expect(badge.getAttribute("data-paused")).toBeNull();
  });

  it("全部暂停时变灰", () => {
    render(<ScheduleBadge schedules={[schedule({ enabled: false })]} now={NOW} />);
    const badge = screen.getByTestId("workbench-card-schedule");
    expect(badge.textContent).toBe("已暂停");
    expect(badge.getAttribute("data-paused")).toBe("true");
  });

  it("没有定时不渲染", () => {
    const { container } = render(<ScheduleBadge schedules={[]} now={NOW} />);
    expect(container.textContent).toBe("");
  });
});
