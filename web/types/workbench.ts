/**
 * 工作台（docs/118）对外契约：`ccpanes.task-thread/1`（docs/119）。
 * 与 `cc-panes-core/src/models/workbench.rs` 一一对应——改一边必须改另一边。
 */

import type { ThreadSchedule } from "./workbenchSchedule";

export const TASK_THREAD_SCHEMA = "ccpanes.task-thread/1";
/** 后端工作台数据变化事件（payload: `{ taskId?: string }`） */
export const WORKBENCH_CHANGED_EVENT = "workbench-changed";

export type WorkbenchLifecycle = "active" | "done" | "archived";
export type WorkbenchState = "needs_you" | "running" | "parked" | "done" | "archived";
export type NeedsYouKind = "reply" | "permission" | "error" | "review";
export type WorkbenchSessionRole = "main" | "worker";

export interface TaskSplit {
  /** 会话记录里的分界点，`turn:<n>` */
  at: string;
  /** system（/clear、新对话）| model | user */
  how: string;
  confidence?: number;
  why?: string;
}

export interface ThreadNeedsYou {
  kind: NeedsYouKind;
  /** 具体问题；拿不到原文时为空串，界面按 kind 给通用文案 */
  question: string;
  options: string[];
  since: string;
  sessionId: string | null;
  /** 父任务亮起是因为哪个子任务 */
  fromChild: string | null;
}

export interface ThreadPane {
  layoutId: string | null;
  layoutName: string | null;
  paneId: string | null;
  tabId: string | null;
}

export interface ThreadSession {
  sessionId: string;
  cli: string;
  role: WorkbenchSessionRole;
  bindingId: string | null;
  pane: ThreadPane | null;
  range: { from: string; to: string | null };
  alive: boolean;
  resumeId: string | null;
  /** 终端状态（SessionStatus 的 camelCase 值）；已不在当前段时为 null */
  status: string | null;
  joinedAt: string;
  endedAt: string | null;
  exitCode: number | null;
  lastTurnEndAt: string | null;
  lastSeenAt: string | null;
  turns: number;
  lastPrompt: string | null;
}

export interface ThreadTimelineEntry {
  at: string;
  /** goal | check | step | decision | blocker | handoff | done */
  kind: string;
  text: string;
  /** user | system | model | agent | fallback */
  by: string;
  refs?: unknown[];
  /** 系统节点的机器可读代码（前端本地化） */
  code?: string;
  sessionId?: string;
}

export interface ThreadDigest {
  source: string;
  model: string | null;
  generatedAt: string;
  cursor: string;
  confidence: number | null;
  done: string | null;
  stoppedAt: string | null;
  needsYou: string | null;
  nextStep: string | null;
}

export interface TaskThread {
  schema: string;
  id: string;
  title: string;
  goal: string | null;
  state: WorkbenchState;
  needsYou: ThreadNeedsYou | null;
  project: { path: string; workspace: string | null };
  relations: {
    parent: string | null;
    children: string[];
    follows: string | null;
    split: TaskSplit | null;
    followedBy: string | null;
    /** 画布上手动连的线（流程 / 关联），本任务在任一端的都在这里；父子 / 接续不重复 */
    links?: WorkbenchTaskLink[];
  };
  sessions: ThreadSession[];
  progress: { done: string[]; now: string | null; next: string[]; percent: number | null };
  timeline: ThreadTimelineEntry[];
  earlier: string | null;
  artifacts: { files: string[]; commits: string[]; branches: string[]; prs: string[]; urls: string[] };
  digest: ThreadDigest | null;
  /** 卡上的定时（见 workbenchSchedule.ts） */
  schedules: ThreadSchedule[];
  locks: string[];
  createdAt: string;
  updatedAt: string;
  // ---- 扩展 ----
  lifecycle: WorkbenchLifecycle;
  origin: string;
  lastTouchedAt: string;
  snoozeUntil: string | null;
  doneAt: string | null;
  suggestDone: boolean;
  childSummary: { total: number; done: number; needsYou: string[] } | null;
  pendingCli: string | null;
}

export interface CreateWorkbenchTaskRequest {
  title: string;
  goal?: string;
  projectPath: string;
  workspaceName?: string;
  parent?: string;
  follows?: string;
  /** 期望由哪个 CLI 的会话来认领 */
  pendingCli?: string;
  origin?: "user" | "agent";
}

/** 局部更新：字段缺省 = 不改，显式 null = 清空 */
export interface UpdateWorkbenchTaskRequest {
  title?: string;
  goal?: string | null;
  lifecycle?: WorkbenchLifecycle;
  parent?: string | null;
  snoozeUntil?: string | null;
  /** 重新等这个 CLI 的会话认领（只对还没有会话的任务生效，并重开认领窗口） */
  pendingCli?: string;
}

export interface ListWorkbenchTasksQuery {
  includeArchived?: boolean;
  workspace?: string;
  states?: WorkbenchState[];
}

/**
 * 任务卡之间的连线种类：flow 流程（A 完成后做 B，有向）、parent 父子（存为子任务的 parent）、
 * related 关联（无向）、follows 接续（拆出任务产生，只读）。
 */
export type WorkbenchLinkKind = "flow" | "parent" | "related" | "follows";

/** 一条连线。父子 / 接续是推导出来的：id 为 `parent:<子任务>` / `follows:<后一个任务>`。 */
export interface WorkbenchTaskLink {
  id: string;
  from: string;
  to: string;
  kind: WorkbenchLinkKind;
  createdAt: string;
  /** user | mcp；推导出来的为 system */
  createdBy: string;
}

export interface CreateWorkbenchLinkRequest {
  from: string;
  to: string;
  kind: WorkbenchLinkKind;
}
