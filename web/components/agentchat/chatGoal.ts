// `/goal`：agent 跨回合一直干到目标达成。命令解析、引擎能力判断和完成提示在这里；
// 目标状态的真源是后端快照（snapshot.goal / goalActions）。
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import "@/i18n/chatGoalResources";
import i18n from "@/i18n";
import type zh from "@/i18n/locales/zh-CN/chatGoal.json";
import { agentChatService, type AcpGoalAction } from "@/services/agentChatService";
import { useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import { useAgentChatStore, type AgentChatSessionState } from "@/stores/useAgentChatStore";
import type { AcpAvailableCommand, AcpChatGoal, AcpChatPhase } from "@/types/agentChat";
import { getErrorMessage } from "@/utils";

export type GoalCommand = AcpGoalAction | { action: "show" };

type TextKey = keyof typeof zh;
const text = (key: TextKey, options: Record<string, unknown> = {}): string => i18n.t(key, { ns: "chatGoal", ...options });

export function parseGoalCommand(input: string): GoalCommand | null {
  const match = /^\/goal(?:\s+([\s\S]*))?$/.exec(input.trim());
  if (!match) return null;
  const argument = (match[1] ?? "").trim();
  const keyword = argument.toLowerCase();
  if (!keyword) return { action: "show" };
  if (keyword === "clear" || keyword === "pause" || keyword === "resume") return { action: keyword };
  return { action: "set", objective: argument };
}

/** 完成 / 已结束的目标只在正文里留痕，不再占着输入框上方。 */
export function openGoal(goal: AcpChatGoal | null | undefined): AcpChatGoal | null {
  return goal && goal.status !== "complete" && goal.status !== "ended" ? goal : null;
}

/** 状态文案键。不能暂停的引擎停下后目标还在，要等用户下一条消息才继续。 */
export function goalStatusKey(goal: AcpChatGoal, actions: readonly string[], phase: AcpChatPhase | undefined): `status_${AcpChatGoal["status"] | "waiting"}` {
  const waiting = goal.status === "active" && phase === "ready" && !actions.includes("pause");
  return `status_${waiting ? "waiting" : goal.status}`;
}

/** 后端没声明目标能力，但 agent 自己广告了 `/goal` 命令：照普通命令发给它。 */
function ownCommand(chat: AgentChatSessionState | undefined): boolean {
  return !chat?.snapshot?.goalActions?.length && Boolean(chat?.availableCommands.some((command) => command.name === "goal"));
}

/** 为什么现在不能执行；null = 可以。 */
function blocker(chat: AgentChatSessionState | undefined, command: GoalCommand, hasAttachments: boolean): string | null {
  const actions = chat?.snapshot?.goalActions ?? [];
  if (actions.length === 0) return text("unsupported");
  if (command.action === "show") return null;
  if (!actions.includes(command.action)) return text("actionUnsupported");
  if (command.action !== "set") return null;
  if (hasAttachments) return text("attachments");
  return chat?.pendingHandoff ? text("handoffFirst") : null;
}

async function applyGoal(chatId: string, action: AcpGoalAction): Promise<boolean> {
  const outcome = await agentChatService.goal(chatId, action);
  if (outcome === "unsupported") throw new Error(text("unsupported"));
  return outcome === "started";
}

/** 按钮与命令共用：失败时在正文里说明，返回是否成功。 */
export async function changeGoal(chatId: string, action: AcpGoalAction): Promise<boolean> {
  try {
    await applyGoal(chatId, action);
    return true;
  } catch (error) {
    if (useAgentChatStore.getState().chats[chatId]) {
      useAgentChatStore.getState().pushNotice(chatId, text("failed", { error: getErrorMessage(error) }));
    }
    return false;
  }
}

/**
 * 输入框发送前先问一声。true = 已处理（或说明了原因并保留原文），调用方不要再发；
 * false = 照常发送 / 排队——设定目标本身是一轮回合，由 submitReservedPrompt 转交。
 */
export function interceptGoalCommand(chatId: string, draft: string, hasAttachments: boolean, setDraft: (value: string) => void): boolean {
  const command = parseGoalCommand(draft);
  const store = useAgentChatStore.getState();
  const chat = store.chats[chatId];
  if (!command || !chat?.snapshot || ownCommand(chat)) return false;
  const reason = blocker(chat, command, hasAttachments);
  if (reason) {
    store.pushNotice(chatId, reason);
    return true;
  }
  const { goal, goalActions = [], phase } = chat.snapshot;
  const direct = goalActions.includes("pause");
  const current = openGoal(goal);
  // clear 例外：不能暂停的引擎续接后要到第一轮才报告目标，照样把清除交给它。
  if (command.action === "show" || (command.action !== "set" && !current && direct)) {
    setDraft("");
    store.pushNotice(chatId, current
      ? text("current", { objective: current.objective, status: text(goalStatusKey(current, goalActions, phase)) })
      : text("none"));
    return true;
  }
  // 能直接改目标的引擎在生成中立即生效，不必排队等这一轮结束。
  if (command.action === "set" && !(direct && phase === "generating")) return false;
  setDraft("");
  void changeGoal(chatId, command).then((done) => {
    if (!useAgentChatStore.getState().chats[chatId]) return;
    if (!done) {
      if (!useAgentChatDraftStore.getState().drafts[chatId]?.text) setDraft(draft);
    } else if (command.action === "set") {
      useAgentChatStore.getState().addUserMessage(chatId, draft.trim(), undefined, [{ type: "text", text: draft.trim() }]);
    }
  });
  return true;
}

/**
 * 已占住发送权的一条消息若是 `/goal`，改走目标接口；不是则返回 null。
 * 返回值：是否因此开始了一轮。不支持时抛错，绝不把 `/goal` 当普通消息发出去。
 */
export function submitGoalPrompt(chatId: string): Promise<boolean> | null {
  const store = useAgentChatStore.getState();
  const chat = store.chats[chatId];
  const prompt = chat?.pendingPrompt?.prompt;
  const command = prompt ? parseGoalCommand(prompt.text) : null;
  if (!prompt || !command || ownCommand(chat)) return null;
  const reason = blocker(chat, command, Boolean(prompt.attachments?.length));
  if (reason) throw new Error(reason);
  if (command.action === "show") return Promise.resolve(false);
  return applyGoal(chatId, command);
}

/** `/` 补全里的目标命令；agent 自己已经广告的不重复列。 */
export function useGoalCommands(chatId: string, advertised: readonly AcpAvailableCommand[]): AcpAvailableCommand[] {
  const { t } = useTranslation("chatGoal");
  const actions = useAgentChatStore((state) => state.chats[chatId]?.snapshot?.goalActions);
  const status = useAgentChatStore((state) => openGoal(state.chats[chatId]?.snapshot?.goal)?.status);
  return useMemo(() => {
    if (!actions?.length) return [];
    const commands: AcpAvailableCommand[] = [];
    if (!advertised.some((command) => command.name === "goal")) commands.push({ name: "goal", description: t("commandSet") });
    if (!status) return commands;
    commands.push({ name: "goal clear", description: t("commandClear") });
    if (status === "active" && actions.includes("pause")) commands.push({ name: "goal pause", description: t("commandPause") });
    if (status !== "active" && actions.includes("resume")) commands.push({ name: "goal resume", description: t("commandResume") });
    return commands;
  }, [actions, status, advertised, t]);
}

export function goalProgress(goal: AcpChatGoal): string {
  const compact = (value: number) => value >= 1_000 ? `${(value / 1_000).toFixed(value >= 100_000 ? 0 : 1)}k` : String(value);
  const parts: string[] = [];
  const seconds = goal.timeUsedSeconds;
  if (seconds) {
    parts.push(seconds < 60 ? text("seconds", { count: seconds })
      : seconds < 3_600 ? text("minutes", { count: Math.floor(seconds / 60) })
        : text("hours", { count: Number((seconds / 3_600).toFixed(1)) }));
  }
  if (goal.tokenBudget) parts.push(text("tokensOf", { used: compact(goal.tokensUsed ?? 0), budget: compact(goal.tokenBudget) }));
  else if (goal.tokensUsed) parts.push(text("tokens", { used: compact(goal.tokensUsed) }));
  if (goal.iterations) parts.push(text("checks", { count: goal.iterations }));
  return parts.join(" · ");
}

// 目标收尾写进正文。订阅挂在模块上：标签在后台时也不漏。等这一轮说完再写，免得插在结论前面。
const finished = new Map<string, AcpChatGoal>();
useAgentChatStore.subscribe((state, previous) => {
  for (const [chatId, chat] of Object.entries(state.chats)) {
    const before = previous.chats[chatId]?.snapshot;
    const snapshot = chat.snapshot;
    if (!snapshot || before === snapshot) continue;
    if (before && openGoal(before.goal) && snapshot.goal && !openGoal(snapshot.goal)) finished.set(chatId, snapshot.goal);
    const goal = finished.get(chatId);
    if (!goal || snapshot.phase === "generating") continue;
    finished.delete(chatId);
    const progress = goalProgress(goal);
    const line = text(goal.status === "complete" ? "completed" : "ended", { objective: goal.objective });
    useAgentChatStore.getState().pushNotice(chatId, progress ? `${line}\n${progress}` : line);
  }
});
