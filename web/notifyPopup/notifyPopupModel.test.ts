import { describe, expect, it } from "vitest";
import type { SessionDirectoryEntry } from "@/ccchan/types";
import type { NotifyPopupCard } from "@/services/notifyPopupService";
import {
  MAX_VISIBLE_CARDS,
  canReply,
  cardHeadingSubject,
  cardTurnPrompt,
  cardMetaParts,
  cardTaskTitle,
  formatDuration,
  splitVisibleCards,
  toNotificationRecord,
} from "./notifyPopupModel";

function card(overrides: Partial<NotifyPopupCard> = {}): NotifyPopupCard {
  return {
    id: "n1",
    sessionId: "abcdef1234567890",
    category: "completed",
    kind: "turn_end",
    title: "✅ Completed",
    timestamp: 1000,
    ...overrides,
  };
}

function entry(overrides: Partial<SessionDirectoryEntry> = {}): SessionDirectoryEntry {
  return { sessionId: "abcdef1234567890", title: "修复登录", viewed: false, ...overrides };
}

describe("splitVisibleCards", () => {
  it("最多叠 4 张，多出的计数", () => {
    const list = [1, 2, 3, 4, 5, 6];
    expect(MAX_VISIBLE_CARDS).toBe(4);
    expect(splitVisibleCards(list)).toEqual({ visible: [1, 2, 3, 4], hiddenCount: 2 });
    expect(splitVisibleCards([1, 2])).toEqual({ visible: [1, 2], hiddenCount: 0 });
    expect(splitVisibleCards([], 4)).toEqual({ visible: [], hiddenCount: 0 });
  });

  it("上限非法时至少显示 1 张", () => {
    expect(splitVisibleCards([1, 2], 0)).toEqual({ visible: [1], hiddenCount: 1 });
  });
});

describe("formatDuration", () => {
  it.each<[number | null | undefined, string | null]>([
    [undefined, null],
    [null, null],
    [-5, null],
    [Number.NaN, null],
    [0, "0s"],
    [45_400, "45s"],
    [60_000, "1m"],
    [192_000, "3m12s"],
    [3_900_000, "1h05m"],
  ])("%s → %s", (ms, expected) => {
    expect(formatDuration(ms)).toBe(expected);
  });
});

describe("toNotificationRecord", () => {
  it("等待输入卡标 requiresInput，其余不标", () => {
    expect(toNotificationRecord(card({ category: "waiting", kind: "waiting_input" })).requiresInput).toBe(true);
    expect(toNotificationRecord(card()).requiresInput).toBeUndefined();
  });

  it("保留 kind / body / 回复时刻，null 字段归一成 undefined", () => {
    const record = toNotificationRecord(card({ body: null, inputPlaceholder: null }), 42);
    expect(record).toMatchObject({ id: "n1", kind: "turn_end", sessionId: "abcdef1234567890", respondedAt: 42 });
    expect(record.body).toBeUndefined();
    expect(record.inputPlaceholder).toBeUndefined();
  });
});

describe("cardTaskTitle / cardMetaParts", () => {
  it("标题取会话目录（侧栏同款命名），目录缺失退回 id 前缀", () => {
    expect(cardTaskTitle(card(), entry())).toBe("修复登录");
    expect(cardTaskTitle(card(), entry({ title: "  " }))).toBe("abcdef12");
    expect(cardTaskTitle(card(), undefined)).toBe("abcdef12");
  });

  it("元信息只放拿得到的：项目 · CLI · 耗时", () => {
    const label = (value: string) => `耗时 ${value}`;
    expect(cardMetaParts(card({ durationMs: 192_000 }), entry({ projectName: "cc-pane", cli: "Claude" }), label))
      .toEqual(["cc-pane", "Claude", "耗时 3m12s"]);
    expect(cardMetaParts(card(), entry(), label)).toEqual([]);
    expect(cardMetaParts(card({ durationMs: 5_000 }), undefined, label)).toEqual(["耗时 5s"]);
  });
});

describe("你的输入：标题 / 元信息改排", () => {
  it("有输入且有项目：标题主语是「项目 (CLI)」，元信息不再重复项目 / CLI", () => {
    const e = entry({ projectName: "cc-pane", cli: "Claude" });
    expect(cardHeadingSubject(card(), e, true)).toBe("cc-pane (Claude)");
    expect(cardHeadingSubject(card(), entry({ projectName: "cc-pane" }), true)).toBe("cc-pane");
    const label = (value: string) => `耗时 ${value}`;
    expect(cardMetaParts(card({ durationMs: 23_000 }), e, label, true)).toEqual(["耗时 23s"]);
  });

  it("没有输入或没有项目：仍用任务标题", () => {
    expect(cardHeadingSubject(card(), entry({ projectName: "cc-pane" }), false)).toBe("修复登录");
    expect(cardHeadingSubject(card(), entry(), true)).toBe("修复登录");
  });

  it("toNotificationRecord 带上快照的输入", () => {
    expect(toNotificationRecord(card(), undefined, "修一下登录").lastPrompt).toBe("修一下登录");
    expect(toNotificationRecord(card()).lastPrompt).toBeUndefined();
  });
});

describe("cardTurnPrompt（只认这张卡那一轮）", () => {
  const ended = card({ timestamp: 30_000, durationMs: 20_000 }); // 本轮 10s 开始、30s 结束

  it("输入时刻落在本轮内：收", () => {
    expect(cardTurnPrompt(ended, entry({ lastPrompt: "本轮", lastPromptAt: 10_500 }))).toBe("本轮");
  });

  it("上一轮的 / 之后某轮的 / 时刻不明：不收", () => {
    expect(cardTurnPrompt(ended, entry({ lastPrompt: "上一轮", lastPromptAt: 2_000 }))).toBeUndefined();
    expect(cardTurnPrompt(ended, entry({ lastPrompt: "下一轮", lastPromptAt: 31_000 }))).toBeUndefined();
    expect(cardTurnPrompt(ended, entry({ lastPrompt: "不明" }))).toBeUndefined();
  });

  it("卡片没有耗时：用目录里的轮次开始，且不能晚于卡片时刻", () => {
    const noDuration = card({ timestamp: 30_000 });
    expect(cardTurnPrompt(noDuration, entry({ lastPrompt: "本轮", lastPromptAt: 12_000, turnStartedAt: 12_000 }))).toBe("本轮");
    expect(cardTurnPrompt(noDuration, entry({ lastPrompt: "新一轮", lastPromptAt: 40_000, turnStartedAt: 40_000 }))).toBeUndefined();
  });
});

describe("canReply", () => {
  it("会话还在目录里（活着）才给回复框", () => {
    expect(canReply(entry())).toBe(true);
    expect(canReply(undefined)).toBe(false);
  });
});
