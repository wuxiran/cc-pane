// 分叉出来的会话会回到引擎默认的模型和权限模式；侧边对话的第一条问题是自动发的，
// 所以发送前先换成主对话正在用的设置，换不成就抛错、不发。
import { agentChatService } from "@/services/agentChatService";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import type { AcpChatSnapshot, AcpConfigOption } from "@/types/agentChat";

const ORDER = ["model", "mode"];
const rank = (option: AcpConfigOption) => {
  const index = ORDER.indexOf(option.category ?? "");
  return index < 0 ? ORDER.length : index;
};
const childSnapshot = (chatId: string) => useAgentChatStore.getState().chats[chatId]?.snapshot;

/** set 不返回新快照，state 事件也可能还在路上，直接问后端。 */
async function refresh(chatId: string): Promise<void> {
  const latest = await agentChatService.get(chatId);
  if (latest && useAgentChatStore.getState().chats[chatId]) useAgentChatStore.getState().setSnapshot(chatId, latest);
}

export async function copySessionSettings(source: AcpChatSnapshot, chatId: string): Promise<void> {
  const options = [...(source.configOptions ?? [])].sort((a, b) => rank(a) - rank(b));
  for (const option of options) {
    const value = option.currentValue;
    if (typeof value !== "string" || !value) continue;
    const target = childSnapshot(chatId)?.configOptions?.find((item) => item.configId === option.configId);
    if (target?.currentValue === value) continue;
    if (!target || (target.options && !target.options.some((choice) => choice.value === value))) {
      if (rank(option) < ORDER.length) throw new Error(`${option.name ?? option.configId}: ${value}`);
      continue;
    }
    await agentChatService.setConfigOption(chatId, option.configId, value);
    // 换模型会改变可选的思维深度等，后面的按新列表判断。
    if (option.category === "model") await refresh(chatId);
  }
  const covered = (category: string) => options.some((option) => option.category === category);
  const model = source.models?.currentModelId;
  if (!covered("model") && model && childSnapshot(chatId)?.models?.currentModelId !== model) await agentChatService.setModel(chatId, model);
  const mode = source.modes?.currentModeId;
  if (!covered("mode") && mode && childSnapshot(chatId)?.modes?.currentModeId !== mode) await agentChatService.setMode(chatId, mode);
  await refresh(chatId);
}
