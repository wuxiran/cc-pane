import { describe, expect, it } from "vitest";
import { nestTaskItems, parentHintOf, workerSummary, type TaskEntry } from "./taskBoardNesting";
import type { TaskItem, TaskKind } from "./taskBoardGroups";
import type { TaskBinding } from "@/types";

function item(tabId: string, taskKind: TaskKind, extra: Partial<TaskItem> = {}): TaskItem {
  return {
    tabId,
    kind: "terminal",
    layoutId: "l1",
    title: tabId,
    firstPrompt: null,
    sessionTitle: null,
    titleRenamed: false,
    pinned: false,
    status: taskKind === "working" ? "thinking" : "idle",
    toolName: null,
    oscProgress: null,
    sessionCount: 1,
    projectName: "",
    engines: [],
    lastActivityAt: null,
    primarySessionId: `s-${tabId}`,
    workspaceId: null,
    projectPath: null,
    sessionIds: [`s-${tabId}`],
    parentTabId: null,
    taskKind,
    since: null,
    ...extra,
  };
}

function binding(id: string, sessionId: string, envelope: Record<string, unknown> | null, extra: Partial<TaskBinding> = {}): TaskBinding {
  return {
    id,
    title: id,
    role: "task",
    projectPath: "/repo",
    cliTool: "claude",
    status: "running",
    progress: 0,
    sortOrder: 0,
    sessionId,
    createdAt: "2026-12-03T00:00:00Z",
    updatedAt: "2026-12-03T00:00:00Z",
    metadata: envelope ? { dispatchEnvelope: { version: 1, mode: "prompt", ...envelope } } : undefined,
    ...extra,
  };
}

const keys = (entries: TaskEntry[]) =>
  entries.map((entry) => (entry.type === "task" ? `${entry.key}[${entry.workers.map((w) => w.tabId).join(",")}]` : `${entry.key}[${entry.workers.map((w) => w.tabId).join(",")}]`));

describe("parentHintOf", () => {
  it("reads the envelope and the parent binding column; null without any hint", () => {
    expect(parentHintOf(binding("b", "s", { parentChatId: "tab-chat", parentTitle: "主控", origin: "agentChat" }))).toMatchObject({
      chatId: "tab-chat",
      title: "主控",
      origin: "agentChat",
    });
    expect(parentHintOf(binding("b", "s", {}, { parentId: "leader" }))?.bindingId).toBe("leader");
    expect(parentHintOf(binding("b", "s", { origin: "external" }))).toBeNull();
    expect(parentHintOf(binding("b", "s", null))).toBeNull();
  });
});

describe("nestTaskItems", () => {
  it("恢复受阻的 worker 会让 master 进入等你处理", () => {
    const worker = item("worker", "blocked", { parentTabId: "master" });
    const board = nestTaskItems([item("master", "settled"), worker], []);

    expect(keys(board.needsYou)).toEqual(["master[worker]"]);
    expect(workerSummary([worker])).toEqual({ total: 1, needsYou: 1, working: 0 });
  });

  it("workers sit under their master, never as top-level rows", () => {
    const board = nestTaskItems(
      [item("master", "settled"), item("w1", "settled"), item("w2", "settled"), item("plain", "settled")],
      [
        binding("b1", "s-w1", { parentSessionId: "s-master", parentTabId: "master" }),
        binding("b2", "s-w2", { parentSessionId: "s-master" }),
      ],
    );
    expect(keys(board.settled)).toEqual(["master[w1,w2]", "plain[]"]);
  });

  it("the frontend tab parent nests too, and grandchildren flatten under the top master", () => {
    const board = nestTaskItems(
      [item("root", "settled"), item("mid", "settled", { parentTabId: "root" }), item("leaf", "settled", { parentTabId: "mid" })],
      [],
    );
    expect(keys(board.settled)).toEqual(["root[mid,leaf]"]);
  });

  it("an Agent Chat master owns workers dispatched from the chat", () => {
    const board = nestTaskItems(
      [item("tab-chat", "settled", { kind: "agent-chat", sessionIds: [], primarySessionId: null }), item("w1", "working")],
      [binding("b1", "s-w1", { origin: "agentChat", parentChatId: "tab-chat", parentTabId: "tab-chat" })],
    );
    // 名下 worker 在跑：master 提到「进行中」
    expect(keys(board.working)).toEqual(["tab-chat[w1]"]);
    expect(board.settled).toEqual([]);
  });

  it("a waiting worker keeps its master in needs-you and is counted", () => {
    const board = nestTaskItems(
      [item("master", "working"), item("w1", "waiting", { since: 5 }), item("w2", "working")],
      [binding("b1", "s-w1", { parentTabId: "master" }), binding("b2", "s-w2", { parentTabId: "master" })],
    );
    expect(keys(board.needsYou)).toEqual(["master[w1,w2]"]);
    const entry = board.needsYou[0];
    expect(workerSummary(entry.workers)).toEqual({ total: 2, needsYou: 1, working: 1 });
  });

  it("parentless dispatches go to the direct group; dead masters to a per-master ended group", () => {
    const board = nestTaskItems(
      [item("d1", "settled"), item("e1", "settled"), item("e2", "waiting"), item("plain", "settled")],
      [
        binding("bd", "s-d1", { origin: "external" }),
        binding("be1", "s-e1", { parentSessionId: "s-gone", parentTitle: "WCS 主控" }),
        binding("be2", "s-e2", { parentSessionId: "s-gone" }),
      ],
    );
    expect(keys(board.needsYou)).toEqual(["ended:s-gone[e1,e2]"]);
    const ended = board.needsYou[0];
    expect(ended.type === "orphans" && ended.reason === "ended" && ended.title).toBe("WCS 主控");
    expect(keys(board.settled)).toEqual(["plain[]", "direct[d1]"]);
  });

  it("a master with its own parentless binding stays top-level", () => {
    const board = nestTaskItems(
      [item("master", "settled"), item("w1", "settled")],
      [binding("bm", "s-master", { origin: "external" }), binding("b1", "s-w1", { parentSessionId: "s-master" })],
    );
    expect(keys(board.settled)).toEqual(["master[w1]"]);
  });

  it("resolves a worker through its parent binding's session", () => {
    const board = nestTaskItems(
      [item("leader", "settled"), item("w1", "settled")],
      [
        binding("leader-b", "s-leader", null, { role: "leader" }),
        binding("b1", "s-w1", {}, { parentId: "leader-b" }),
      ],
    );
    expect(keys(board.settled)).toEqual(["leader[w1]"]);
  });

  it("self-parent and cycles do not hide rows", () => {
    const board = nestTaskItems(
      [item("a", "settled", { parentTabId: "b" }), item("b", "settled", { parentTabId: "a" }), item("c", "settled", { parentTabId: "c" })],
      [],
    );
    const all = board.settled.flatMap((entry) => (entry.type === "task" ? [entry.item.tabId, ...entry.workers.map((w) => w.tabId)] : entry.workers.map((w) => w.tabId)));
    expect(all.sort()).toEqual(["a", "b", "c"]);
  });

  it("needs-you entries sort by the earliest waiting member", () => {
    const board = nestTaskItems(
      [item("m1", "waiting", { since: 30 }), item("m2", "settled"), item("w", "waiting", { since: 10 })],
      [binding("b", "s-w", { parentTabId: "m2" })],
    );
    expect(keys(board.needsYou)).toEqual(["m2[w]", "m1[]"]);
  });
});
