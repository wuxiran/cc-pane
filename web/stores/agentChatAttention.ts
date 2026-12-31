import type { AcpChatSnapshot } from "@/types/agentChat";
import { useAgentChatStore, type AgentChatSessionState } from "./useAgentChatStore";
import { usePanesStore } from "./usePanesStore";
import { useTabAttentionStore, type AttentionReason } from "./useTabAttentionStore";
import { useTabViewStateStore } from "./useTabViewStateStore";

type AgentChatAttentionEvent =
  | { kind: "state"; previousPhase?: AcpChatSnapshot["phase"] }
  | { kind: "requests" }
  | { kind: "turn-ended"; stopReason: string; error?: string | null };

function clearTransientAttention(chatId: string, reason?: AttentionReason): void {
  const attention = useTabAttentionStore.getState();
  const entry = attention.entries[chatId];
  if (entry && entry.reason !== "completed" && (!reason || entry.reason === reason)) {
    attention.clearAttention(chatId);
  }
}

function markHiddenAttention(chatId: string, reason: "error" | "waiting-input"): void {
  if (!useTabViewStateStore.getState().aggregate[chatId]?.anyVisible) {
    useTabAttentionStore.getState().markAttention(chatId, reason);
  }
}

function syncRequests(chatId: string, chat: AgentChatSessionState): void {
  if (chat.pendingPermissions.length > 0 || chat.pendingElicitations.length > 0) {
    markHiddenAttention(chatId, "waiting-input");
  } else {
    clearTransientAttention(chatId, "waiting-input");
  }
}

function syncSnapshot(
  chatId: string,
  chat: AgentChatSessionState,
  previousPhase: AcpChatSnapshot["phase"] | undefined,
): void {
  const snapshot = chat.snapshot;
  if (snapshot?.phase === "failed" || (snapshot?.phase === "exited" && snapshot.error)) {
    clearTransientAttention(chatId);
    markHiddenAttention(chatId, "error");
    return;
  }
  if (snapshot?.phase === "starting" || (snapshot?.phase === "generating" && previousPhase !== "generating")) {
    clearTransientAttention(chatId);
  }
  syncRequests(chatId, chat);
}

export function syncAgentChatAttention(chatId: string, event: AgentChatAttentionEvent): void {
  const tab = usePanesStore.getState().findTabAcrossLayouts(chatId)?.tab;
  const chat = useAgentChatStore.getState().chats[chatId];
  if (tab?.contentType !== "agent-chat" || !chat || chat.replay) return;
  if (event.kind === "state") {
    syncSnapshot(chatId, chat, event.previousPhase);
  } else if (event.kind === "requests") {
    syncRequests(chatId, chat);
  } else {
    clearTransientAttention(chatId);
    if (event.stopReason === "error" || event.error?.trim()) {
      markHiddenAttention(chatId, "error");
    } else if (event.stopReason === "end_turn") {
      useTabAttentionStore.getState().markAttention(chatId, "completed");
    }
  }
}
