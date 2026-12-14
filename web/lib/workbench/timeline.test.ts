import { describe, expect, it } from "vitest";
import { iso, makeSession, makeThread, T0 } from "@/test/utils/workbenchFixtures";
import { HOUR_MS, MINUTE_MS } from "./threads";
import { buildSwitchGraph, buildTimeline, nestWorkerLanes, timeToRatio, type TimelineLane } from "./timeline";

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

  describe("worker 泳道缩进挂在 leader 下面", () => {
    const leader = makeSession({ sessionId: "leader", joinedAt: iso(T0), alive: false, range: { from: "turn:1", to: null }, endedAt: iso(T0 + HOUR_MS) });
    const worker = makeSession({ sessionId: "w1", cli: "codex", role: "worker", joinedAt: iso(T0 + 30 * MINUTE_MS) });
    const orchestrated = makeThread({ id: "O", title: "编排", sessions: [leader, worker] });
    // 另一个更早开始、仍活着的会话：不缩进时它会排在 leader 和 worker 之间
    const other = makeThread({
      id: "X",
      title: "别的事",
      sessions: [makeSession({ sessionId: "other", joinedAt: iso(T0 + 10 * MINUTE_MS) })],
    });

    it("worker 紧跟 leader、depth=1，即使排序会把别的泳道插在中间", () => {
      const data = buildTimeline([orchestrated, other], now, 24);
      expect(data.lanes.map((lane) => [lane.sessionId, lane.depth])).toEqual([
        ["other", 0],
        ["leader", 0],
        ["w1", 1],
      ]);
      expect(data.lanes[2]).toMatchObject({ role: "worker", leaderSessionId: "leader", cli: "codex" });
      expect(data.lanes[1]).toMatchObject({ role: "main", leaderSessionId: null });
    });

    it("同任务多个 main：挂到 worker 加入时正在做这件事的那个", () => {
      const early = makeSession({ sessionId: "early", joinedAt: iso(T0), endedAt: iso(T0 + 20 * MINUTE_MS), alive: false });
      const late = makeSession({ sessionId: "late", joinedAt: iso(T0 + 25 * MINUTE_MS) });
      const thread = makeThread({ id: "O", sessions: [early, late, worker] });
      const data = buildTimeline([thread], now, 24);
      const lane = data.lanes.find((item) => item.sessionId === "w1");
      expect(lane?.leaderSessionId).toBe("late");
      const order = data.lanes.map((item) => item.sessionId);
      expect(order.indexOf("w1")).toBe(order.indexOf("late") + 1);
    });

    it("worker 在拆出去的子任务里：去父任务找 leader", () => {
      const parent = makeThread({ id: "P", sessions: [makeSession({ sessionId: "leader", joinedAt: iso(T0) })] });
      const child = makeThread({ id: "C", relations: { parent: "P" }, sessions: [worker] });
      const data = buildTimeline([child, parent], now, 24);
      expect(data.lanes.map((lane) => [lane.sessionId, lane.depth])).toEqual([
        ["leader", 0],
        ["w1", 1],
      ]);
    });

    it("leader 不在时间窗口里：worker 留在顶层，但仍记着 leader", () => {
      const oldLeader = makeSession({ sessionId: "leader", joinedAt: iso(T0 - 10 * HOUR_MS), endedAt: iso(T0 - 9 * HOUR_MS), alive: false });
      const thread = makeThread({ id: "O", sessions: [oldLeader, worker] });
      const data = buildTimeline([thread], now, 3);
      expect(data.lanes).toHaveLength(1);
      expect(data.lanes[0]).toMatchObject({ sessionId: "w1", depth: 0, leaderSessionId: "leader" });
    });

    it("找不到任何 main 会话的 worker 不挂", () => {
      const thread = makeThread({ id: "O", sessions: [worker] });
      const data = buildTimeline([thread], now, 24);
      expect(data.lanes[0]).toMatchObject({ sessionId: "w1", depth: 0, leaderSessionId: null });
    });

    it("nestWorkerLanes 只挂到 main 泳道下，同一 leader 的多个 worker 保持原顺序", () => {
      const lane = (sessionId: string, role: "main" | "worker", leaderSessionId: string | null): TimelineLane => ({
        sessionId,
        cli: "claude",
        alive: true,
        role,
        leaderSessionId,
        depth: 0,
        segments: [],
        nodes: [],
      });
      const nested = nestWorkerLanes([
        lane("w2", "worker", "L"),
        lane("w-of-w", "worker", "w2"),
        lane("L", "main", null),
        lane("w3", "worker", "L"),
      ]);
      expect(nested.map((item) => [item.sessionId, item.depth])).toEqual([
        ["w-of-w", 0],
        ["L", 0],
        ["w2", 1],
        ["w3", 1],
      ]);
    });
  });
});
