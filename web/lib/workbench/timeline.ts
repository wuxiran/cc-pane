/**
 * 时间线与切换图的数据推导（docs/118 §7.1 时间线、§7.8 切换图）。
 * 泳道 = 会话（窗口），段 = 任务在这个窗口里的时间段（对应 `sessions[].range`）。
 */
import type { TaskThread, WorkbenchState } from "@/types/workbench";
import { HOUR_MS, parseTime } from "./threads";

export interface TimelineSegment {
  taskId: string;
  title: string;
  state: WorkbenchState;
  startMs: number;
  endMs: number;
  /** 会话此刻仍在做这件事 */
  current: boolean;
  /** 正在等你（从这个时间点起画斜纹） */
  waitingSinceMs: number | null;
}

export interface TimelineNode {
  taskId: string;
  atMs: number;
  kind: string;
  text: string;
  code: string | null;
  by: string;
}

export type TimelineLaneRole = "main" | "worker";

export interface TimelineLane {
  sessionId: string;
  cli: string;
  alive: boolean;
  /** 会话最近一段的身份：worker 是 leader 派出去干活的 */
  role: TimelineLaneRole;
  /** worker 的 leader：同任务（或父任务）里派它出来的 main 会话；main 泳道恒为 null */
  leaderSessionId: string | null;
  /** 0 = 顶层；1 = 缩进挂在 leader 泳道下面（leader 泳道也在这条时间线里才挂） */
  depth: 0 | 1;
  segments: TimelineSegment[];
  nodes: TimelineNode[];
}

export interface TimelineData {
  startMs: number;
  endMs: number;
  lanes: TimelineLane[];
}

/** 时间范围：近 3 小时 / 近 24 小时 / 近 7 天（docs/118 §7.1）。 */
export const TIMELINE_WINDOWS_HOURS = [3, 24, 168] as const;
export type TimelineWindowHours = (typeof TIMELINE_WINDOWS_HOURS)[number];

interface RawSegment {
  thread: TaskThread;
  sessionId: string;
  cli: string;
  alive: boolean;
  role: TimelineLaneRole;
  rangeFrom: number;
  joinedMs: number;
  endedMs: number | null;
  current: boolean;
}

function turnOf(range: string): number {
  const value = Number(range.replace(/^turn:/, ""));
  return Number.isFinite(value) ? value : 0;
}

function rawSegments(threads: readonly TaskThread[]): Map<string, RawSegment[]> {
  const bySession = new Map<string, RawSegment[]>();
  for (const thread of threads) {
    for (const session of thread.sessions) {
      const joinedMs = parseTime(session.joinedAt);
      if (joinedMs === null) continue;
      const list = bySession.get(session.sessionId) ?? [];
      list.push({
        thread,
        sessionId: session.sessionId,
        cli: session.cli,
        alive: session.alive,
        role: session.role === "worker" ? "worker" : "main",
        rangeFrom: turnOf(session.range.from),
        joinedMs,
        endedMs: parseTime(session.endedAt),
        current: session.range.to === null,
      });
      bySession.set(session.sessionId, list);
    }
  }
  for (const list of bySession.values()) {
    list.sort((a, b) => a.rangeFrom - b.rangeFrom || a.joinedMs - b.joinedMs);
  }
  return bySession;
}

/** 一个 main 会话「在场」的程度：worker 加入时它正做着这件事 > 它更早加入 > 其他。 */
function leaderScore(joinedMs: number, endedMs: number | null, atMs: number): number {
  if (joinedMs > atMs) return 0;
  return endedMs === null || endedMs >= atMs ? 2 : 1;
}

/** 在一个任务里找派出 worker 的 main 会话；同分取加入时间离 worker 最近的。 */
function pickLeader(thread: TaskThread, workerId: string, atMs: number): string | null {
  let best: { sessionId: string; score: number; distance: number } | null = null;
  for (const session of thread.sessions) {
    if (session.role !== "main" || session.sessionId === workerId) continue;
    const joinedMs = parseTime(session.joinedAt);
    if (joinedMs === null) continue;
    const score = leaderScore(joinedMs, parseTime(session.endedAt), atMs);
    const distance = Math.abs(atMs - joinedMs);
    if (!best || score > best.score || (score === best.score && distance < best.distance)) {
      best = { sessionId: session.sessionId, score, distance };
    }
  }
  return best?.sessionId ?? null;
}

/**
 * worker 的 leader：编排时 worker 归到 leader 所在任务（后端 signals.rs），
 * 所以先在同任务里找 main 会话；同任务没有再看父任务（拆出去的子任务）。
 */
function leaderOf(raws: readonly RawSegment[], byId: ReadonlyMap<string, TaskThread>): string | null {
  for (let index = raws.length - 1; index >= 0; index -= 1) {
    const raw = raws[index];
    if (raw.role !== "worker") continue;
    const own = pickLeader(raw.thread, raw.sessionId, raw.joinedMs);
    if (own) return own;
    const parent = raw.thread.relations.parent ? byId.get(raw.thread.relations.parent) : undefined;
    const fromParent = parent ? pickLeader(parent, raw.sessionId, raw.joinedMs) : null;
    if (fromParent) return fromParent;
  }
  return null;
}

/**
 * worker 泳道紧跟在它的 leader 泳道后面、缩进一级（借 Neon 时间线「worker 作为子泳道」的做法，
 * 这里按真实的 leader 会话挂，而不是只按布局分组）。leader 不在这条时间线里的 worker 留在顶层。
 */
export function nestWorkerLanes(lanes: readonly TimelineLane[]): TimelineLane[] {
  const mains = new Set(lanes.filter((lane) => lane.role === "main").map((lane) => lane.sessionId));
  const workersByLeader = new Map<string, TimelineLane[]>();
  const top: TimelineLane[] = [];
  for (const lane of lanes) {
    const leader = lane.role === "worker" ? lane.leaderSessionId : null;
    if (leader && mains.has(leader)) {
      workersByLeader.set(leader, [...(workersByLeader.get(leader) ?? []), { ...lane, depth: 1 }]);
    } else {
      top.push({ ...lane, depth: 0 });
    }
  }
  return top.flatMap((lane) => [lane, ...(workersByLeader.get(lane.sessionId) ?? [])]);
}

/** 按会话排出泳道。`windowHours` 只裁剪显示范围，不丢数据。 */
export function buildTimeline(
  threads: readonly TaskThread[],
  now: number,
  windowHours: number = 24,
): TimelineData {
  const startMs = now - windowHours * HOUR_MS;
  const byId = new Map(threads.map((thread) => [thread.id, thread]));
  const lanes: TimelineLane[] = [];
  for (const [sessionId, raws] of rawSegments(threads)) {
    const segments: TimelineSegment[] = [];
    raws.forEach((raw, index) => {
      const next = raws[index + 1];
      const end = raw.endedMs ?? (raw.current ? now : next?.joinedMs ?? parseTime(raw.thread.updatedAt) ?? now);
      if (end < startMs) return;
      const waiting =
        raw.current && raw.thread.needsYou?.sessionId === sessionId
          ? parseTime(raw.thread.needsYou.since)
          : null;
      segments.push({
        taskId: raw.thread.id,
        title: raw.thread.title,
        state: raw.thread.state,
        startMs: Math.max(raw.joinedMs, startMs),
        endMs: Math.min(Math.max(end, raw.joinedMs), now),
        current: raw.current,
        waitingSinceMs: waiting === null ? null : Math.max(waiting, startMs),
      });
    });
    if (segments.length === 0) continue;
    const taskIds = new Set(raws.map((raw) => raw.thread.id));
    const nodes: TimelineNode[] = [];
    for (const raw of raws) {
      if (!taskIds.has(raw.thread.id)) continue;
      for (const entry of raw.thread.timeline) {
        if (entry.sessionId && entry.sessionId !== sessionId) continue;
        const atMs = parseTime(entry.at);
        if (atMs === null || atMs < startMs || atMs > now) continue;
        nodes.push({
          taskId: raw.thread.id,
          atMs,
          kind: entry.kind,
          text: entry.text,
          code: entry.code ?? null,
          by: entry.by,
        });
      }
    }
    const last = raws[raws.length - 1];
    lanes.push({
      sessionId,
      cli: last.cli,
      alive: last.alive && last.current,
      role: last.role,
      leaderSessionId: last.role === "worker" ? leaderOf(raws, byId) : null,
      depth: 0,
      segments,
      nodes: dedupeNodes(nodes),
    });
  }
  lanes.sort((a, b) => Number(b.alive) - Number(a.alive) || a.segments[0].startMs - b.segments[0].startMs);
  return { startMs, endMs: now, lanes: nestWorkerLanes(lanes) };
}

function dedupeNodes(nodes: TimelineNode[]): TimelineNode[] {
  const seen = new Set<string>();
  return nodes
    .sort((a, b) => a.atMs - b.atMs)
    .filter((node) => {
      const key = `${node.taskId}:${node.atMs}:${node.kind}:${node.code ?? ""}`;
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
}

/** 时间 → 横坐标比例（0..1）。 */
export function timeToRatio(ms: number, data: Pick<TimelineData, "startMs" | "endMs">): number {
  const span = data.endMs - data.startMs;
  if (span <= 0) return 0;
  return Math.min(1, Math.max(0, (ms - data.startMs) / span));
}

// ============ 切换图 ============

export interface SwitchNode {
  taskId: string;
  title: string;
  state: WorkbenchState;
  current: boolean;
}

export interface SwitchArrow {
  fromTaskId: string;
  toTaskId: string;
  at: string;
  /** system（/clear、新对话：确定性）| model | user */
  how: string;
  why: string | null;
  confidence: number | null;
}

export interface SwitchRow {
  sessionId: string;
  cli: string;
  alive: boolean;
  nodes: SwitchNode[];
  arrows: SwitchArrow[];
}

/** 每个窗口（会话）一行，从左到右是它先后做过的任务（docs/118 §7.8）。 */
export function buildSwitchGraph(threads: readonly TaskThread[]): SwitchRow[] {
  const rows: SwitchRow[] = [];
  for (const [sessionId, raws] of rawSegments(threads)) {
    const nodes: SwitchNode[] = [];
    const arrows: SwitchArrow[] = [];
    raws.forEach((raw, index) => {
      const previous = nodes[nodes.length - 1];
      if (previous?.taskId === raw.thread.id) {
        previous.current = previous.current || raw.current;
        return;
      }
      nodes.push({ taskId: raw.thread.id, title: raw.thread.title, state: raw.thread.state, current: raw.current });
      if (previous && index > 0) {
        const split = raw.thread.relations.follows === previous.taskId ? raw.thread.relations.split : null;
        arrows.push({
          fromTaskId: previous.taskId,
          toTaskId: raw.thread.id,
          at: new Date(raw.joinedMs).toISOString(),
          how: split?.how ?? "user",
          why: split?.why ?? null,
          confidence: split?.confidence ?? null,
        });
      }
    });
    const last = raws[raws.length - 1];
    rows.push({ sessionId, cli: last.cli, alive: last.alive && last.current, nodes, arrows });
  }
  return rows.sort((a, b) => b.arrows.length - a.arrows.length || Number(b.alive) - Number(a.alive));
}
