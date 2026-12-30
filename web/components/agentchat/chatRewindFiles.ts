// 「从这里编辑」能不能顺带恢复文件：必须能证明某个回合检查点就是这条消息开的那一轮。
import { agentRuntimeService } from "@/services/agentRuntimeService";
import { turnCheckpointService } from "@/services/turnCheckpointService";
import type { AcpContentBlock, AgentChatItem } from "@/types/agentChat";
import type { TurnCheckpointReview } from "@/types/turnCheckpoint";
import type { UserItem } from "./chatRewindMessage";

const lastText = (blocks: unknown): string | null => {
  if (!Array.isArray(blocks)) return null;
  const texts = (blocks as AcpContentBlock[]).filter((block) => block?.type === "text");
  return texts[texts.length - 1]?.text ?? "";
};

/**
 * 气泡先入列、检查点后建立，所以本轮的检查点落在「这条气泡」与「下一条气泡」之间；
 * 再核对运行记录里的原文。回放出来的旧消息时间不对，自然匹配不上，也就不提供恢复。
 */
export async function findRewindFiles(
  chatId: string, items: readonly AgentChatItem[], target: UserItem,
): Promise<TurnCheckpointReview | null> {
  const next = items.slice(items.indexOf(target) + 1).find((item) => item.type === "user");
  const later = (await turnCheckpointService.list(chatId))
    .map((record) => ({ record, at: Date.parse(record.createdAt) }))
    .filter(({ at }) => at >= target.at)
    .sort((left, right) => left.at - right.at);
  const first = later[0];
  if (!first || (next && first.at >= next.at)) return null;
  const page = await agentRuntimeService.events(first.record.turnId);
  const payload = page.events[0]?.payload as { prompt?: unknown } | undefined;
  const expected = target.promptBlocks ? lastText(target.promptBlocks) : target.text;
  if (lastText(payload?.prompt) !== expected) return null;
  const review = await turnCheckpointService.reviewSince(chatId, first.record.id);
  return review.canRestore && review.files.length > 0 ? review : null;
}
