// 布局气泡的数据桥：
// - 收 hook 实时推送的「上一次输入」（Claude / Grok）；
// - 会话开始新一轮时，没收到实时推送的（Codex、重启后）去转录里补读；
// - 后台布局里的会话做完 / 出错时打「没看」标记，切到该布局即清除。
import { useEffect } from "react";
import { listenIfTauri, invokeIfTauri } from "@/services/runtime";
import { useActivityBarStore, usePanesStore, useTerminalStatusStore } from "@/stores";
import { useSessionPromptStore } from "@/stores/useSessionPromptStore";
import type { TerminalStatusInfo } from "@/types";
import { AGENT_BUSY_STATUSES, layoutSessionIds, RUNNING_BUBBLE_STATUSES } from "./layoutPromptBubble";

/** 新一轮开始后等多久去读转录（Codex 写转录有延迟）。 */
const TRANSCRIPT_READ_DELAY_MS = 2_000;
/** 这么短之内收到过实时推送就不再读转录。 */
const LIVE_FRESH_MS = 15_000;

/**
 * 从转录补读最后一次输入。`turnStartedAt`：为哪一轮补读——读回来时若已开始了新一轮，
 * 读到的可能是新一轮的句子，丢弃；否则把这句归到那一轮（通知卡「你的输入」据此归属）。
 */
export async function fetchSessionPrompt(sessionId: string, turnStartedAt?: number): Promise<void> {
  try {
    const prompt = await invokeIfTauri<string | null>("get_session_last_prompt", {
      ptySessionId: sessionId,
    });
    if (!prompt) return;
    const store = useSessionPromptStore.getState();
    if (turnStartedAt !== undefined && store.turnStartedAt[sessionId] !== turnStartedAt) return;
    store.setPrompt(sessionId, prompt, false, turnStartedAt);
  } catch {
    // 读不到就继续显示状态文案，不打扰
  }
}

/** 已经补读过的会话：气泡和标签小标题都要用，同一个会话只读一次。 */
const requested = new Set<string>();

export function ensureSessionPrompt(sessionId: string): void {
  if (requested.has(sessionId)) return;
  requested.add(sessionId);
  void fetchSessionPrompt(sessionId);
}

function isRunning(info: TerminalStatusInfo | undefined): boolean {
  return Boolean(info && RUNNING_BUBBLE_STATUSES.has(info.status));
}

export function useSessionPromptBridge(): void {
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listenIfTauri<{ ptySessionId: string; prompt: string }>("session-last-prompt", (event) => {
      const { ptySessionId, prompt } = event.payload;
      if (!ptySessionId || !prompt) return;
      // 用户提交了一句 = 新一轮开始（含「等你输入」后的回复）；这句即归属这一轮。
      const now = Date.now();
      const store = useSessionPromptStore.getState();
      store.markTurnStarted(ptySessionId, now);
      store.setPrompt(ptySessionId, prompt, true, now);
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    const timers = new Set<ReturnType<typeof setTimeout>>();
    const unsubscribe = useTerminalStatusStore.subscribe((state, prev) => {
      if (state.statusMap === prev.statusMap) return;
      // 不在分屏终端界面时，当前布局也算没在看
      const visible = new Set(
        useActivityBarStore.getState().appViewMode === "panes" ? layoutSessionIds(usePanesStore.getState().rootPane) : [],
      );
      const store = useSessionPromptStore.getState();
      for (const [sessionId, info] of state.statusMap) {
        const before = prev.statusMap.get(sessionId);
        if (before?.status === info.status) continue;
        if (isRunning(info) && !isRunning(before)) {
          store.clearUnseen([sessionId]);
          // 从「等你输入」恢复运行多半是批准权限后继续，仍是同一轮，不算新一轮；
          // 那种情况下的补读不归属任何一轮（不给通知卡张冠李戴）。
          const newTurn = before?.status !== "waitingInput";
          const turnStartedAt = newTurn ? Date.now() : undefined;
          if (turnStartedAt !== undefined) store.markTurnStarted(sessionId, turnStartedAt);
          const timer = setTimeout(() => {
            timers.delete(timer);
            const liveAt = useSessionPromptStore.getState().liveAt[sessionId] ?? 0;
            if (Date.now() - liveAt > LIVE_FRESH_MS) void fetchSessionPrompt(sessionId, turnStartedAt);
          }, TRANSCRIPT_READ_DELAY_MS);
          timers.add(timer);
          continue;
        }
        if (visible.has(sessionId) || !before) continue;
        const failed = info.status === "error" || (info.status === "exited" && (info.exitCode ?? 0) !== 0);
        if (failed) store.markUnseen(sessionId, "failed");
        else if (
          (info.status === "idle" || info.status === "exited") &&
          (AGENT_BUSY_STATUSES.has(before.status) || (isRunning(before) && Boolean(store.prompts[sessionId])))
        ) {
          store.markUnseen(sessionId, "done");
        }
      }
    });
    return () => {
      unsubscribe();
      for (const timer of timers) clearTimeout(timer);
    };
  }, []);

  // 你正在看的布局：清掉它的「没看」标记
  const rootPane = usePanesStore((s) => s.rootPane);
  const inPanes = useActivityBarStore((s) => s.appViewMode === "panes");
  useEffect(() => {
    if (inPanes) useSessionPromptStore.getState().clearUnseen(layoutSessionIds(rootPane));
  }, [rootPane, inPanes]);
}
