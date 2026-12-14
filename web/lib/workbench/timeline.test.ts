import { describe, expect, it } from "vitest";
import { iso, makeSession, makeThread, T0 } from "@/test/utils/workbenchFixtures";
import { HOUR_MS, MINUTE_MS } from "./threads";
import { buildSwitchGraph, buildTimeline, timeToRatio } from "./timeline";

describe("workbench timeline", () => {
  const now = T0 + 2 * HOUR_MS;
  // 同一个窗口 s1：先做 A，/clear 后做 B（B 接续 A）。
  const taskA = makeThread({
    id: "A",
    title: "A",
    state: "parked",
    sessions: [makeSession({ sessionId: "s1", range: { from: "turn:1", to: "turn:3" }, joinedAt: iso(T0) })],
    updatedAt: iso(T0 + HOUR_MS),
  });
  const taskB = makeThread({
    id: "B",
    title: "B",
    state: "needs_you",
    needsYou: { kind: "reply", question: "", options: [], since: iso(T0 + 90 * MINUTE_MS), sessionId: "s1", fromChild: null },
    relations: { follows: "A", split: { at: "turn:4", how: "system", why: "/clear" } },
    sessions: [makeSession({ sessionId: "s1", range: { from: "turn:4", to: null }, joinedAt: iso(T0 + HOUR_MS) })],
    timeline: [{ at: iso(T0 + 90 * MINUTE_MS), kind: "blocker", text: "", by: "system", code: "waiting_input", sessionId: "s1" }],
  });

  it("一个会话一条泳道，段按 range 先后排，正在等你的段画斜纹", () => {
    const data = buildTimeline([taskB, taskA], now, 24);
    expect(data.lanes).toHaveLength(1);
    const lane = data.lanes[0];
    expect(lane.segments.map((segment) => segment.taskId)).toEqual(["A", "B"]);
    expect(lane.segments[0].endMs).toBe(T0 + HOUR_MS);
    expect(lane.segments[1]).toMatchObject({ current: true, endMs: now, waitingSinceMs: T0 + 90 * MINUTE_MS });
    expect(lane.nodes.map((node) => node.code)).toEqual(["waiting_input"]);
  });

  it("时间窗口外的段被裁掉", () => {
    const data = buildTimeline([taskA], T0 + 30 * HOUR_MS, 6);
    expect(data.lanes).toHaveLength(0);
  });

  it("timeToRatio 夹在 0..1", () => {
    const span = { startMs: 0, endMs: 100 };
    expect(timeToRatio(-5, span)).toBe(0);
    expect(timeToRatio(50, span)).toBe(0.5);
    expect(timeToRatio(500, span)).toBe(1);
  });

  it("切换图：箭头带切分方式与原因，可合并回去", () => {
    const rows = buildSwitchGraph([taskA, taskB]);
    expect(rows).toHaveLength(1);
    expect(rows[0].nodes.map((node) => node.taskId)).toEqual(["A", "B"]);
    expect(rows[0].arrows).toEqual([
      expect.objectContaining({ fromTaskId: "A", toTaskId: "B", how: "system", why: "/clear" }),
    ]);
  });
});
