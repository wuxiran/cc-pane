import { describe, expect, it } from "vitest";
import { makeSession, makeThread } from "@/test/utils/workbenchFixtures";
import { currentSessions, SNOOZE_MORNING_HOUR, snoozedUntil, snoozeUntil } from "./snooze";

describe("snooze", () => {
  const now = new Date(2026, 11, 13, 22, 30, 0);

  it("1 小时后 / 明早 9 点（本地时间，跨天）", () => {
    expect(new Date(snoozeUntil("hour", now)).getTime() - now.getTime()).toBe(60 * 60 * 1000);
    const morning = new Date(snoozeUntil("morning", now));
    expect(morning.getDate()).toBe(14);
    expect(morning.getHours()).toBe(SNOOZE_MORNING_HOUR);
    expect(morning.getMinutes()).toBe(0);
  });

  it("只有未到点的提醒算数", () => {
    const future = makeThread({ snoozeUntil: new Date(now.getTime() + 1000).toISOString() });
    const past = makeThread({ snoozeUntil: new Date(now.getTime() - 1000).toISOString() });
    expect(snoozedUntil(future, now.getTime())).not.toBeNull();
    expect(snoozedUntil(past, now.getTime())).toBeNull();
    expect(snoozedUntil(makeThread({ snoozeUntil: "garbage" }), now.getTime())).toBeNull();
    expect(snoozedUntil(makeThread({}), now.getTime())).toBeNull();
  });

  it("能拆出 / 移走的只有活着且段没结束的会话", () => {
    const thread = makeThread({
      sessions: [
        makeSession({ sessionId: "live" }),
        makeSession({ sessionId: "dead", alive: false }),
        makeSession({ sessionId: "closed", range: { from: "turn:0", to: "turn:4" } }),
      ],
    });
    expect(currentSessions(thread).map((session) => session.sessionId)).toEqual(["live"]);
  });
});
