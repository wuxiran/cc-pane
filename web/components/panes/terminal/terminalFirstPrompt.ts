// 首句（initialPrompt）的「首启 vs 恢复」判定：init 路径与布局激活补建路径共用。
//
// 首启标签可能落在不可见的布局里（如从工作台新建任务：面板区隐藏），PTY 由激活补建
// 路径延后创建——那仍是这个标签的第一次创建，首句必须带上。真正的恢复/重连则绝不
// 重放：快照落盘时剥掉 initialPrompt（layoutLifecycle），创建成功后 clearTabInitialPrompt。
import { usePanesStore } from "@/stores";

export interface FirstPromptSource {
  restoring?: boolean;
  savedSessionId?: string | null;
  sessionId?: string | null;
  initialPrompt?: string;
}

/** 本次创建应携带的首句：只有从未建过会话、仍带着首句的新标签才有；恢复/重连一律 undefined。 */
export function pendingFirstPrompt(props: FirstPromptSource): string | undefined {
  if (props.restoring || props.savedSessionId || props.sessionId) return undefined;
  return props.initialPrompt || undefined;
}

/** 首句已随 createSession 消费：从标签上清掉，之后的恢复/重连拿不到它。 */
export function consumeFirstPrompt(tabId: string | undefined, prompt: string | undefined): void {
  if (prompt && tabId) usePanesStore.getState().clearTabInitialPrompt(tabId);
}
