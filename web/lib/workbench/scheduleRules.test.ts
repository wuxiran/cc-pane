import { describe, expect, it } from "vitest";
import i18n from "@/i18n";
import {
  allSchedulesIdle,
  draftFromSchedule,
  emptyScheduleDraft,
  formatScheduleSummary,
  nextScheduledRun,
  requestFromDraft,
  shortTime,
  type ScheduleDraft,
} from "./scheduleRules";
import type { ScheduleOptions, ScheduleRule, ThreadSchedule } from "@/types/workbenchSchedule";

const zh = i18n.getFixedT("zh-CN", "workbench");
const en = i18n.getFixedT("en", "workbench");

function summary(rule: ScheduleRule, options: ScheduleOptions = {}, lang: "zh-CN" | "en" = "zh-CN") {
  return formatScheduleSummary(rule, options, lang === "zh-CN" ? zh : en, lang);
}

function schedule(overrides: Partial<ThreadSchedule> = {}): ThreadSchedule {
  return {
    id: "ws-1",
    taskId: "wt-1",
    rule: { kind: "interval", every: 30, unit: "minutes", days: [] },
    options: {},
    prompt: null,
    enabled: true,
    nextRunAt: "2026-12-17T02:30:00.000Z",
    runCount: 0,
    queuedFor: null,
    anchorAt: "2026-12-17T02:00:00.000Z",
    lastRunAt: null,
    createdAt: "2026-12-17T02:00:00.000Z",
    updatedAt: "2026-12-17T02:00:00.000Z",
    summary: "每 30 分钟",
    recentRuns: [],
    ...overrides,
  };
}

describe("formatScheduleSummary", () => {
  it("把规则和选项写成人话（中文）", () => {
    expect(summary({ kind: "interval", every: 30, unit: "minutes", days: [1, 2, 3, 4, 5] }, { window: { start: "09:00", end: "18:00" } })).toBe(
      "工作日 每 30 分钟 · 09:00–18:00",
    );
    expect(summary({ kind: "interval", every: 2, unit: "hours" })).toBe("每 2 小时");
    expect(summary({ kind: "daily", times: ["14:00", "09:00"] })).toBe("每天 09:00、14:00");
    expect(summary({ kind: "weekly", days: [0, 6], times: ["10:00"] })).toBe("周末 10:00");
    expect(summary({ kind: "weekly", days: [1, 2, 3, 4, 5], times: ["09:30"] })).toBe("工作日 09:30");
    expect(summary({ kind: "monthly", day: 1, times: ["09:00"] }, { maxRuns: 3 })).toBe("每月 1 日 09:00 · 最多 3 次");
    expect(summary({ kind: "once", at: "2026-12-20T10:30" })).toBe("仅一次 2026-12-20 10:30");
    expect(summary({ kind: "cron", expr: " */5 * * * * " }, { endDate: "2027-01-31" })).toBe("cron */5 * * * * · 至 2027-01-31");
    expect(summary({ kind: "daily", times: ["09:00"] }, { startDate: "2026-12-20", endDate: "2026-12-31" })).toBe("每天 09:00 · 2026-12-20 至 2026-12-31");
  });

  it("英文同样可读，星期名走本地化", () => {
    expect(summary({ kind: "interval", every: 15, unit: "minutes", days: [1, 2, 3, 4, 5] }, {}, "en")).toBe("Weekdays every 15 min");
    expect(summary({ kind: "weekly", days: [3, 1], times: ["10:00"] }, { startDate: "2026-12-20" }, "en")).toBe("Mon, Wed 10:00 · from 2026-12-20");
  });
});

describe("草稿 ↔ 请求", () => {
  it("工作日是每周一到五的快捷方式，往返不丢信息", () => {
    const draft: ScheduleDraft = {
      ...emptyScheduleDraft(new Date(2026, 11, 17, 10, 0)),
      kind: "workdays",
      times: ["09:00", "", "09:00", "14:00"],
      windowOn: true,
      maxRuns: "5",
      overlap: "queue",
      prompt: "  看看有没有报错 ",
    };
    const request = requestFromDraft(draft);
    expect(request.rule).toEqual({ kind: "weekly", days: [1, 2, 3, 4, 5], times: ["09:00", "14:00"] });
    expect(request.options).toEqual({ missed: "catch_up", overlap: "queue", window: { start: "09:00", end: "18:00" }, maxRuns: 5 });
    expect(request.prompt).toBe("看看有没有报错");
    const back = draftFromSchedule(schedule({ rule: request.rule, options: request.options, prompt: request.prompt ?? null }));
    expect(back.kind).toBe("workdays");
    expect(back.windowOn).toBe(true);
    expect(back.maxRuns).toBe("5");
    expect(back.overlap).toBe("queue");
  });

  it("一次性不带时间段 / 次数；空 prompt = 用卡的目标", () => {
    const draft: ScheduleDraft = { ...emptyScheduleDraft(), kind: "once", onceAt: "2026-12-20T10:30", windowOn: true, maxRuns: "2" };
    const request = requestFromDraft(draft);
    expect(request.rule).toEqual({ kind: "once", at: "2026-12-20T10:30" });
    expect(request.options).toEqual({ missed: "catch_up", overlap: "skip" });
    expect(request.prompt).toBeNull();
  });

  it("每隔：间隔至少 1，cron 去空白", () => {
    expect(requestFromDraft({ ...emptyScheduleDraft(), kind: "interval", every: 0 }).rule).toMatchObject({ every: 1 });
    expect(requestFromDraft({ ...emptyScheduleDraft(), kind: "cron", cron: "  0 9 * * 1-5 " }).rule).toEqual({ kind: "cron", expr: "0 9 * * 1-5" });
  });
});

describe("下次时间", () => {
  it("今天只写时分，别的日子带月/日", () => {
    const now = new Date(2026, 11, 17, 9, 0).getTime();
    expect(shortTime(new Date(2026, 11, 17, 10, 30).toISOString(), now)).toBe("10:30");
    expect(shortTime(new Date(2026, 11, 20, 8, 5).toISOString(), now)).toBe("12/20 08:05");
    expect(shortTime(null, now)).toBeNull();
  });

  it("卡上最近的一次只看启用的；全停了算空闲", () => {
    const a = schedule({ id: "a", nextRunAt: "2026-12-17T05:00:00.000Z" });
    const b = schedule({ id: "b", nextRunAt: "2026-12-17T03:00:00.000Z", enabled: false });
    const c = schedule({ id: "c", nextRunAt: "2026-12-17T04:00:00.000Z" });
    expect(nextScheduledRun([a, b, c])).toBe("2026-12-17T04:00:00.000Z");
    expect(allSchedulesIdle([a])).toBe(false);
    expect(allSchedulesIdle([b])).toBe(true);
    expect(allSchedulesIdle([schedule({ nextRunAt: null })])).toBe(true);
    expect(allSchedulesIdle([])).toBe(false);
  });
});
