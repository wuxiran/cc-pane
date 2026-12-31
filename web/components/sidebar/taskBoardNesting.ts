// 任务视图的 master → worker 嵌套：worker 不再平铺成顶层行，而是折叠在派发它的 master 下。
// 纯函数，与渲染解耦（惯例同 taskBoardGroups.ts）。
//
// worker → master 的解析顺序：
// 1. 标签自己的 parentTabId（launch 时前端记下的派发方标签，仅同布局）；
// 2. 该标签会话对应的 TaskBinding 的派发信封：parentChatId（Agent 对话 = 标签 id）→ parentTabId
//    → 父 TaskBinding 的标签 / 会话 → parentSessionId（派发时 master 的 PTY）。
// 有父信息却找不到活 master 的 → 「master 已结束」组（同一 master 归一组，带派发时记下的标题）；
// 有 TaskBinding 但没有任何父信息的（ctl / 外部派发、旧数据）→ 「直接派发」组；
// 没有 TaskBinding 的普通标签照旧是顶层行。
// master 本身不会被收进上述两组：它名下有 worker，就以顶层行出现。
import type { TaskBinding } from "@/types";
import type { TaskItem, TaskKind } from "./taskBoardGroups";

/** 派发信封里的父信息（全部可缺失，兼容旧数据）。 */
export interface DispatchParentHint {
  tabId: string | null;
  chatId: string | null;
  sessionId: string | null;
  bindingId: string | null;
  title: string | null;
  origin: string | null;
}

function str(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function envelopeOf(binding: TaskBinding): Record<string, unknown> | null {
  const metadata = binding.metadata;
  if (!metadata || typeof metadata !== "object") return null;
  const envelope = (metadata as Record<string, unknown>).dispatchEnvelope;
  return envelope && typeof envelope === "object" ? (envelope as Record<string, unknown>) : null;
}

/** 绑定的父信息；完全没有「谁派的」线索时为 null。 */
export function parentHintOf(binding: TaskBinding): DispatchParentHint | null {
  const envelope = envelopeOf(binding) ?? {};
  const hint: DispatchParentHint = {
    tabId: str(envelope.parentTabId),
    chatId: str(envelope.parentChatId),
    sessionId: str(envelope.parentSessionId),
    bindingId: str(binding.parentId) ?? str(envelope.parentBindingId),
    title: str(envelope.parentTitle),
    origin: str(envelope.origin),
  };
  return hint.tabId || hint.chatId || hint.sessionId || hint.bindingId ? hint : null;
}

/** 绑定是不是派发出来的任务（有派发信封）；手工建的 / plan 登记的绑定不算。 */
function isDispatched(binding: TaskBinding): boolean {
  return envelopeOf(binding) !== null || !!binding.parentId;
}

export type OrphanReason = "direct" | "ended";

/** 任务视图的一项：顶层任务（可带 worker），或「直接派发 / master 已结束」组。 */
export type TaskEntry =
  | { type: "task"; key: string; item: TaskItem; workers: TaskItem[] }
  | { type: "orphans"; key: string; reason: OrphanReason; title: string | null; workers: TaskItem[] };

export interface NestedTaskBoard {
  needsYou: TaskEntry[];
  working: TaskEntry[];
  settled: TaskEntry[];
}

type Parent =
  | { type: "tab"; tabId: string }
  | { type: "ended"; key: string; title: string | null }
  | { type: "direct" };

const NEEDS_YOU: ReadonlySet<TaskKind> = new Set(["blocked", "error", "waiting", "done"]);

type Section = keyof NestedTaskBoard;

function sectionOf(kind: TaskKind): Section {
  if (NEEDS_YOU.has(kind)) return "needsYou";
  return kind === "working" ? "working" : "settled";
}

const SECTION_RANK: Record<Section, number> = { needsYou: 0, working: 1, settled: 2 };

/** worker 数与其中「等你处理」的个数（master 行上的汇总徽标）。 */
export function workerSummary(workers: readonly TaskItem[]): { total: number; needsYou: number; working: number } {
  let needsYou = 0;
  let working = 0;
  for (const worker of workers) {
    if (NEEDS_YOU.has(worker.taskKind)) needsYou++;
    else if (worker.taskKind === "working") working++;
  }
  return { total: workers.length, needsYou, working };
}

function newest(a: TaskBinding | undefined, b: TaskBinding): TaskBinding {
  if (!a) return b;
  return (b.updatedAt ?? b.createdAt ?? "") > (a.updatedAt ?? a.createdAt ?? "") ? b : a;
}

/**
 * 把任务项按 master 嵌套并分三段。
 * - 顶层任务所在段 = 它与名下 worker 中最靠前的一段（任一 worker 等你处理，master 就留在「等你处理」）；
 * - 「等你处理 / 进行中」按进入该状态的时刻从早到晚；「已结束」保持布局序，孤儿组垫底。
 */
export function nestTaskItems(items: readonly TaskItem[], bindings: readonly TaskBinding[]): NestedTaskBoard {
  const byTab = new Map<string, TaskItem>();
  const tabBySession = new Map<string, string>();
  for (const item of items) {
    byTab.set(item.tabId, item);
    for (const session of item.sessionIds ?? []) tabBySession.set(session, item.tabId);
    if (item.primarySessionId) tabBySession.set(item.primarySessionId, item.tabId);
  }
  const bindingById = new Map<string, TaskBinding>();
  const bindingByTab = new Map<string, TaskBinding>();
  for (const binding of bindings) {
    bindingById.set(binding.id, binding);
    if (!isDispatched(binding)) continue;
    const tab = (binding.sessionId && tabBySession.get(binding.sessionId)) || (binding.tabId && byTab.has(binding.tabId) ? binding.tabId : null);
    if (tab) bindingByTab.set(tab, newest(bindingByTab.get(tab), binding));
  }

  const liveTab = (tabId: string | null | undefined, self: string): string | null =>
    tabId && tabId !== self && byTab.has(tabId) ? tabId : null;
  const liveSession = (sessionId: string | null | undefined, self: string): string | null =>
    liveTab(sessionId ? tabBySession.get(sessionId) : null, self);

  const parentOf = (item: TaskItem): Parent | null => {
    const own = liveTab(item.parentTabId, item.tabId);
    if (own) return { type: "tab", tabId: own };
    const binding = bindingByTab.get(item.tabId);
    if (!binding) return null;
    const hint = parentHintOf(binding);
    if (!hint) return { type: "direct" };
    const parentBinding = hint.bindingId ? bindingById.get(hint.bindingId) : undefined;
    const found =
      liveTab(hint.chatId, item.tabId) ??
      liveTab(hint.tabId, item.tabId) ??
      liveTab(parentBinding?.tabId, item.tabId) ??
      liveSession(parentBinding?.sessionId, item.tabId) ??
      liveSession(hint.sessionId, item.tabId);
    if (found) return { type: "tab", tabId: found };
    const key = hint.chatId ?? hint.tabId ?? hint.sessionId ?? hint.bindingId ?? "";
    return { type: "ended", key, title: hint.title ?? parentBinding?.title ?? null };
  };

  const parents = new Map<string, Parent | null>();
  for (const item of items) parents.set(item.tabId, parentOf(item));

  // 顶层祖先：沿 tab 父链上溯；遇环则自己当顶层
  const rootOf = (tabId: string): string => {
    const seen = new Set<string>([tabId]);
    let current = tabId;
    for (;;) {
      const parent = parents.get(current);
      if (parent?.type !== "tab") return current;
      if (seen.has(parent.tabId)) return tabId;
      seen.add(parent.tabId);
      current = parent.tabId;
    }
  };

  const workersOf = new Map<string, TaskItem[]>();
  const roots: TaskItem[] = [];
  for (const item of items) {
    const root = rootOf(item.tabId);
    if (root === item.tabId) roots.push(item);
    else workersOf.set(root, [...(workersOf.get(root) ?? []), item]);
  }

  const entries: TaskEntry[] = [];
  const orphans = new Map<string, Extract<TaskEntry, { type: "orphans" }>>();
  for (const item of roots) {
    const workers = workersOf.get(item.tabId) ?? [];
    const parent = parents.get(item.tabId);
    // 有 worker 的 master 一律顶层；其余按自己的父信息进孤儿组
    if (workers.length === 0 && (parent?.type === "direct" || parent?.type === "ended")) {
      const key = parent.type === "direct" ? "direct" : `ended:${parent.key}`;
      let group = orphans.get(key);
      if (!group) {
        group = {
          type: "orphans",
          key,
          reason: parent.type,
          title: parent.type === "ended" ? parent.title : null,
          workers: [],
        };
        orphans.set(key, group);
      }
      if (!group.title && parent.type === "ended") group.title = parent.title;
      group.workers.push(item);
      continue;
    }
    entries.push({ type: "task", key: item.tabId, item, workers });
  }
  entries.push(...orphans.values());

  const board: NestedTaskBoard = { needsYou: [], working: [], settled: [] };
  const sinceOf = new Map<TaskEntry, number | null>();
  for (const entry of entries) {
    const members = entry.type === "task" ? [entry.item, ...entry.workers] : entry.workers;
    let section: Section = "settled";
    for (const member of members) {
      const candidate = sectionOf(member.taskKind);
      if (SECTION_RANK[candidate] < SECTION_RANK[section]) section = candidate;
    }
    // 排序时刻：该段里最早进入状态的成员
    let since: number | null = null;
    for (const member of members) {
      if (sectionOf(member.taskKind) !== section || member.since === null) continue;
      since = since === null ? member.since : Math.min(since, member.since);
    }
    sinceOf.set(entry, since);
    board[section].push(entry);
  }
  const byOldest = (a: TaskEntry, b: TaskEntry): number => {
    const sa = sinceOf.get(a) ?? null;
    const sb = sinceOf.get(b) ?? null;
    if (sa === sb) return 0;
    if (sa === null) return 1;
    if (sb === null) return -1;
    return sa - sb;
  };
  board.needsYou.sort(byOldest);
  board.working.sort(byOldest);
  return board;
}
