import { describe, expect, it } from "vitest";
import { makeSession, makeThread, needsYouThread, T0, iso } from "@/test/utils/workbenchFixtures";
import {
  countByState,
  latestPrompt,
  matchesSearch,
  MINUTE_MS,
  minutesSince,
  needsYouQueue,
  parentCandidates,
  projectName,
  resumableSession,
  sortForDisplay,
  targetSession,
  waitUrgency,
  zoneKeyOf,
} from "./threads";

describe("workbench threads helpers", () => {
  it("waitUrgency 按 10 分钟 / 1 小时分档", () => {
    expect(waitUrgency(null)).toBe("normal");
    expect(waitUrgency(9)).toBe("normal");
    expect(waitUrgency(10)).toBe("warn");
    expect(waitUrgency(59)).toBe("warn");
    expect(waitUrgency(60)).toBe("strong");
    expect(minutesSince(iso(T0), T0 + 5 * MINUTE_MS + 30_000)).toBe(5);
    expect(minutesSince("not a date", T0)).toBeNull();
  });

  it("needsYouQueue：等回复/授权 → 报错 → 待验收，同类等得最久的在上，不重复列父任务", () => {
    const threads = [
      needsYouThread("review", "review", T0 - 90 * MINUTE_MS),
      needsYouThread("reply-new", "reply", T0 - 1 * MINUTE_MS),
      needsYouThread("error", "error", T0 - 5 * MINUTE_MS),
      needsYouThread("perm-old", "permission", T0 - 30 * MINUTE_MS),
      makeThread({
        id: "parent",
        state: "needs_you",
        needsYou: { kind: "reply", question: "", options: [], since: iso(T0), sessionId: null, fromChild: "reply-new" },
      }),
      makeThread({ id: "running", state: "running" }),
    ];
    expect(needsYouQueue(threads).map((thread) => thread.id)).toEqual(["perm-old", "reply-new", "error", "review"]);
  });

  it("countByState 与 sortForDisplay 的分组顺序", () => {
    const threads = [
      makeThread({ id: "done", state: "done" }),
      makeThread({ id: "parked-new", state: "parked", lastTouchedAt: iso(T0) }),
      makeThread({ id: "parked-old", state: "parked", lastTouchedAt: iso(T0 - 1000) }),
      makeThread({ id: "run", state: "running" }),
      needsYouThread("need", "reply", T0),
    ];
    expect(countByState(threads)).toMatchObject({ needsYou: 1, running: 1, parked: 2, done: 1 });
    expect(sortForDisplay(threads).map((thread) => thread.id)).toEqual(["need", "run", "parked-old", "parked-new", "done"]);
  });

  it("targetSession 优先在等你的会话，其次活着的 main", () => {
    const thread = makeThread({
      needsYou: { kind: "permission", question: "", options: [], since: iso(T0), sessionId: "worker-1", fromChild: null },
      sessions: [
        makeSession({ sessionId: "main-1" }),
        makeSession({ sessionId: "worker-1", role: "worker" }),
        makeSession({ sessionId: "dead", alive: false }),
      ],
    });
    expect(targetSession(thread)?.sessionId).toBe("worker-1");
    expect(targetSession({ ...thread, needsYou: null })?.sessionId).toBe("main-1");
    expect(targetSession({ ...thread, sessions: [makeSession({ alive: false })] })).toBeNull();
  });

  it("resumableSession 取最近一个带 resumeId 的 main", () => {
    const thread = makeThread({
      sessions: [
        makeSession({ sessionId: "a", alive: false, resumeId: "r-a" }),
        makeSession({ sessionId: "w", alive: false, role: "worker", resumeId: "r-w" }),
        makeSession({ sessionId: "b", alive: false, resumeId: "r-b" }),
        makeSession({ sessionId: "c", alive: false }),
      ],
    });
    expect(resumableSession(thread)?.resumeId).toBe("r-b");
  });

  it("区域键与搜索", () => {
    expect(projectName("C:\\work\\repo\\")).toBe("repo");
    expect(zoneKeyOf(makeThread())).toBe("ws:ws-a");
    expect(zoneKeyOf(makeThread({ project: { workspace: null, path: "/x/beta" } }))).toBe("project:beta");
    const thread = makeThread({ title: "Fix login", sessions: [makeSession({ lastPrompt: "refactor the OAuth flow" })] });
    expect(matchesSearch(thread, "oauth")).toBe(true);
    expect(matchesSearch(thread, "  ")).toBe(true);
    expect(matchesSearch(thread, "billing")).toBe(false);
  });

  it("parentCandidates：只给顶层任务，自己有子任务时不能降级", () => {
    const parent = makeThread({ id: "p", relations: { children: ["c"] } });
    const child = makeThread({ id: "c", relations: { parent: "p" } });
    const loner = makeThread({ id: "l" });
    const archived = makeThread({ id: "a", state: "archived" });
    const all = [parent, child, loner, archived];
    expect(parentCandidates(all, loner).map((thread) => thread.id)).toEqual(["p"]);
    expect(parentCandidates(all, parent)).toEqual([]);
  });

  it("latestPrompt：取最后一次输入；只说过一句（就是标题）时不重复", () => {
    const thread = (title: string, lastPrompt: string | null) =>
      makeThread({ title, sessions: [makeSession({ lastPrompt })] });
    expect(latestPrompt(thread("算一下账", "再把\n剩下 10 个找出来"))).toBe("再把 剩下 10 个找出来");
    expect(latestPrompt(thread("算一下账", "算一下账"))).toBeNull();
    expect(latestPrompt(thread("很长的第一句…", "很长的第一句话后面还有"))).toBeNull();
    expect(latestPrompt(thread("算一下账", null))).toBeNull();
    expect(latestPrompt(makeThread())).toBeNull();
  });
});
