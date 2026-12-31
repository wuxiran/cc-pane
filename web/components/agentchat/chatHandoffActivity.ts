import type { AgentChatItem } from "@/types/agentChat";

export const HANDOFF_MAX_COMMANDS = 8;

function oneLine(value: string): string {
  return value.replace(/\s+/g, " ").trim();
}

export function latestHandoffPlan(items: readonly AgentChatItem[]): string[] {
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (item.type !== "plan") continue;
    return item.entries.filter((entry) => entry.content.trim()).map((entry) =>
      `- [${oneLine(entry.status || "unknown")}] ${oneLine(entry.content)}`,
    );
  }
  return [];
}

export function recentHandoffCommands(items: readonly AgentChatItem[]): string[] {
  const commands: string[] = [];
  for (let index = items.length - 1; index >= 0 && commands.length < HANDOFF_MAX_COMMANDS; index -= 1) {
    const item = items[index];
    if (item.type !== "tool_call" || item.parentToolCallId || item.call.kind !== "execute") continue;
    const title = item.call.title?.trim();
    if (title) commands.unshift(`- [${item.call.status ?? "unknown"}] ${oneLine(title)}`);
  }
  return commands;
}
