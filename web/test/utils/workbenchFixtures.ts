/** 工作台测试夹具：按需覆写字段，其余给出合法缺省。 */
import { TASK_THREAD_SCHEMA, type TaskThread, type ThreadSession } from "@/types/workbench";

export const T0 = Date.parse("2026-12-13T10:00:00Z");

export function iso(ms: number): string {
  return new Date(ms).toISOString();
}

export function makeSession(overrides: Partial<ThreadSession> = {}): ThreadSession {
  return {
    sessionId: "s1",
    cli: "claude",
    role: "main",
    bindingId: null,
    pane: null,
    range: { from: "turn:1", to: null },
    alive: true,
    resumeId: null,
    status: "idle",
    joinedAt: iso(T0),
    endedAt: null,
    exitCode: null,
    lastTurnEndAt: null,
    lastSeenAt: null,
    turns: 1,
    lastPrompt: null,
    ...overrides,
  };
}

type ThreadOverrides = Omit<Partial<TaskThread>, "relations" | "project"> & {
  relations?: Partial<TaskThread["relations"]>;
  project?: Partial<TaskThread["project"]>;
};

export function makeThread(overrides: ThreadOverrides = {}): TaskThread {
  const { relations, project, ...rest } = overrides;
  return {
    schema: TASK_THREAD_SCHEMA,
    id: "t1",
    title: "Task one",
    goal: null,
    state: "parked",
    needsYou: null,
    project: { path: "/repo/alpha", workspace: "ws-a", ...project },
    relations: { parent: null, children: [], follows: null, split: null, followedBy: null, ...relations },
    sessions: [],
    progress: { done: [], now: null, next: [], percent: null },
    timeline: [],
    earlier: null,
    artifacts: { files: [], commits: [], branches: [], prs: [], urls: [] },
    digest: null,
    schedules: [],
    locks: [],
    createdAt: iso(T0),
    updatedAt: iso(T0),
    lifecycle: "active",
    origin: "auto",
    lastTouchedAt: iso(T0),
    snoozeUntil: null,
    doneAt: null,
    suggestDone: false,
    childSummary: null,
    pendingCli: null,
    ...rest,
  };
}

export function needsYouThread(
  id: string,
  kind: "reply" | "permission" | "error" | "review",
  sinceMs: number,
  extra: ThreadOverrides = {},
): TaskThread {
  return makeThread({
    id,
    title: `Task ${id}`,
    state: "needs_you",
    needsYou: { kind, question: "", options: [], since: iso(sinceMs), sessionId: `${id}-s`, fromChild: null },
    sessions: [makeSession({ sessionId: `${id}-s` })],
    ...extra,
  });
}
