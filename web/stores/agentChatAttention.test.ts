import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { agentChatService } from "@/services/agentChatService";
import type { Panel } from "@/types";
import type { AcpChatEvent, AcpChatSnapshot } from "@/types/agentChat";
import { ensureAgentChatListener, dropAgentChatState } from "./agentChatEvents";
import { useAgentChatStore } from "./useAgentChatStore";
import { usePanesStore } from "./usePanesStore";
import { useTabAttentionStore } from "./useTabAttentionStore";
import { useTabViewStateStore } from "./useTabViewStateStore";

vi.mock("@/services/agentChatService", () => ({ agentChatService: { listen: vi.fn() } }));
vi.mock("./agentChatTranscript", () => ({ persistAgentChatTranscript: vi.fn(), applyRestoredTranscript: vi.fn() }));

const CHAT = "attention-chat";
let dispatch!: (event: AcpChatEvent) => void;
const emit = (kind: string, payload: unknown, chatId = CHAT) => dispatch({ chatId, kind, payload });
const state = (phase: AcpChatSnapshot["phase"]) => emit("state", { chatId: CHAT, engineId: "claude", phase, acpSessionId: "session-a" });
const entry = () => useTabAttentionStore.getState().entries[CHAT];
const complete = () => emit("turn_ended", { stopReason: "end_turn", error: null });
const permit = (requestKey = "approval") => emit("permission_request", { requestKey, params: { options: [] } });
const question = () => emit("elicitation_request", { requestKey: "question", params: { mode: "form", message: "Question" } });

beforeAll(() => {
  vi.mocked(agentChatService.listen).mockImplementation(async (handler) => {
    dispatch = handler;
    return () => {};
  });
  ensureAgentChatListener();
});

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(10_000);
  useAgentChatStore.setState({ chats: {} });
  useTabAttentionStore.setState({ entries: {} });
  useTabViewStateStore.setState({ views: {}, aggregate: {} });
  const rootPane: Panel = {
    type: "panel", id: "panel-1", activeTabId: CHAT,
    tabs: [{ id: CHAT, title: "Agent", contentType: "agent-chat", projectId: "p1", projectPath: "/repo", sessionId: null }],
  };
  usePanesStore.setState({
    rootPane, activePaneId: rootPane.id, currentLayoutId: "layout-1",
    layouts: [{ id: "layout-1", name: "Layout", rootPane, activePaneId: rootPane.id }],
  });
  state("ready");
});

afterEach(() => {
  dropAgentChatState(CHAT);
  useTabAttentionStore.setState({ entries: {} });
  vi.useRealTimers();
});

describe("Agent chat attention event wiring", () => {
  it.each(["active", "visible", "hidden"] as const)("keeps a completed turn pending review when %s", (visibility) => {
    useTabViewStateStore.getState().reportView(CHAT, "primary", visibility);
    state("generating");
    complete();
    state("ready");
    expect(entry()).toEqual({ reason: "completed", at: 10_000 });
  });

  it("does not interpret startup, engine handoff or process exit as a completed turn", () => {
    state("starting");
    state("ready");
    state("exited");
    expect(entry()).toBeUndefined();
  });

  it("does not mark replayed history as a newly completed turn", () => {
    emit("history_replay", { phase: "begin", acpSessionId: "session-a" });
    complete();
    emit("history_replay", { phase: "commit", acpSessionId: "session-a" });
    state("ready");
    expect(entry()).toBeUndefined();
  });

  it.each(["cancelled", "interrupted"])("does not mark a %s turn as completed", (stopReason) => {
    permit();
    emit("turn_ended", { stopReason, error: null });
    expect(entry()).toBeUndefined();
  });

  it("clears waiting only after all permission and question requests are resolved", () => {
    permit();
    question();
    expect(entry()?.reason).toBe("waiting-input");
    emit("permission_resolved", { requestKey: "approval" });
    expect(entry()?.reason).toBe("waiting-input");
    emit("elicitation_cancelled", { requestKey: "question" });
    expect(entry()).toBeUndefined();
  });

  it("keeps waiting while another approval is still pending", () => {
    permit("first");
    permit("second");
    emit("permission_resolved", { requestKey: "first" });
    expect(entry()?.reason).toBe("waiting-input");
    emit("permission_resolved", { requestKey: "second" });
    expect(entry()).toBeUndefined();
  });

  it("ignores transient requests and failures while visible", () => {
    useTabViewStateStore.getState().reportView(CHAT, "primary", "visible");
    permit();
    question();
    emit("turn_ended", { stopReason: "error", error: "request failed" });
    state("failed");
    expect(entry()).toBeUndefined();
  });

  it.each([
    { stopReason: "error", error: null },
    { stopReason: "end_turn", error: "request failed" },
  ])("keeps background errors through the ready event", (payload) => {
    emit("turn_ended", payload);
    state("ready");
    expect(entry()?.reason).toBe("error");
    state("generating");
    expect(entry()).toBeUndefined();
  });

  it("marks a failed process and clears the error on restart", () => {
    state("failed");
    expect(entry()?.reason).toBe("error");
    state("starting");
    expect(entry()).toBeUndefined();
  });

  it.each(["waiting-input", "error"] as const)("replaces stale %s with completion", (reason) => {
    useTabAttentionStore.getState().markAttention(CHAT, reason);
    complete();
    expect(entry()?.reason).toBe("completed");
  });

  it("preserves unacknowledged completion across a new turn and ignores stale acknowledgement", () => {
    complete();
    const completedAt = entry()!.at;
    state("starting");
    state("ready");
    state("generating");
    expect(entry()?.reason).toBe("completed");
    emit("permission_resolved", { requestKey: "missing" });
    expect(entry()?.at).toBe(completedAt);
    vi.setSystemTime(20_000);
    complete();
    useTabAttentionStore.getState().acknowledgeCompletion(CHAT, completedAt);
    expect(entry()).toEqual({ reason: "completed", at: 20_000 });
  });

  it("ignores events from closed chats, headless bots and non-chat tabs", () => {
    emit("turn_ended", { stopReason: "end_turn" }, "headless-bot");
    const rootPane: Panel = {
      type: "panel", id: "panel-1", activeTabId: CHAT,
      tabs: [{ id: CHAT, title: "Shell", contentType: "terminal", projectId: "p1", projectPath: "/repo", sessionId: "pty-1" }],
    };
    usePanesStore.setState({ rootPane, layouts: [{ id: "layout-1", name: "Layout", rootPane, activePaneId: rootPane.id }] });
    complete();
    usePanesStore.setState({ rootPane: { ...rootPane, tabs: [] }, layouts: [] });
    complete();
    expect(useTabAttentionStore.getState().entries).toEqual({});
  });
});
