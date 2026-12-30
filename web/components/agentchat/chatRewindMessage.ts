// 「从这里编辑」的消息拆装：气泡 → 可编辑文字 + 原样保留的附件 → 新的 prompt；以及与后端对账用的投影。
import type { AcpRewindRequest } from "@/services/agentChatService";
import type { SubmittedChatPrompt } from "@/stores/agentChatPromptSubmission";
import type { AgentChatSessionState } from "@/stores/useAgentChatStore";
import type { AcpContentBlock, AgentChatAttachment, AgentChatItem } from "@/types/agentChat";
import { buildPromptBlocks } from "./chatPrompt";

export type UserItem = Extract<AgentChatItem, { type: "user" }>;

export interface EditableMessage {
  text: string;
  /** 只发给 agent 的启动指令（正文前面那段），编辑后仍带上。 */
  lead: string;
  /** 图片和文件引用，原样重发；正文里的 `@文件` 按新文字重新生成。 */
  kept: AcpContentBlock[];
  attachments: AgentChatAttachment[];
  /** 恢复出来的旧消息只剩附件名，内容已经没有了。 */
  lostAttachments: string[];
}

const LEAD_SEPARATOR = "\n\n---\n\n";
const isHandoffContext = (text: string) => text.trimStart().startsWith("<handoff_context>");
const linkUris = (blocks: readonly AcpContentBlock[]) =>
  new Set(blocks.filter((block) => block.type === "resource_link").map((block) => String(block.uri)));

export function readEditableMessage(item: UserItem, cwd: string): EditableMessage {
  const blocks = item.promptBlocks ?? [];
  const attached = item.attachments ?? [];
  const texts = blocks.flatMap((block) => block.type === "text" && block.text && !isHandoffContext(block.text) ? [block.text] : []);
  const last = texts[texts.length - 1] ?? "";
  let text = texts.length > 0 ? texts.join("\n") : blocks.length > 0 ? "" : item.text;
  let lead = "";
  if (item.text && (last === item.text || last.endsWith(LEAD_SEPARATOR + item.text))) {
    text = item.text;
    lead = last.slice(0, last.length - item.text.length);
  }
  const attachedBlocks = buildPromptBlocks("", attached, cwd);
  const attachedUris = linkUris(attachedBlocks);
  const mentionedUris = linkUris(buildPromptBlocks(text, [], cwd));
  const seen = new Set<string>();
  const kept = (blocks.length > 0 ? blocks : attachedBlocks).filter((block) => {
    if (block.type === "text") return false;
    if (block.type !== "resource_link") return true;
    const uri = String(block.uri);
    if (seen.has(uri) || (mentionedUris.has(uri) && !attachedUris.has(uri))) return false;
    seen.add(uri);
    return true;
  });
  const attachments = item.attachments ?? kept.flatMap((block): AgentChatAttachment[] =>
    block.type === "image" && typeof block.data === "string"
      ? [{ name: "image", mimeType: String(block.mimeType ?? "image/png"), data: block.data, kind: "image" }] : []);
  return {
    text, lead, kept, attachments,
    lostAttachments: kept.length === 0 ? item.attachmentLabels ?? [] : [],
  };
}

/** 没有可发的内容时返回 null。 */
export function composeEditedPrompt(original: EditableMessage, value: string, cwd: string): SubmittedChatPrompt | null {
  const text = value.trim();
  if (!text && original.kept.length === 0) return null;
  const blocks = buildPromptBlocks(text, [], cwd).map((block) =>
    block.type === "text" ? { ...block, text: original.lead + text } : block);
  return {
    text,
    ...(original.attachments.length > 0 ? { attachments: original.attachments } : {}),
    promptBlocks: [...original.kept, ...blocks],
  };
}

/** 后端按内容对账，图片数据不必带过去。 */
function projectBlocks(item: UserItem): AcpContentBlock[] {
  const blocks = item.promptBlocks?.length ? item.promptBlocks : [{ type: "text", text: item.text }];
  return blocks.map((block) => block.type === "image" ? { type: "image" } : block);
}

/** 目标不属于当前会话（只读前缀）时返回 null：引擎里没有它，没法退。 */
export function buildRewindRequest(
  chat: Pick<AgentChatSessionState, "items" | "transcriptStart">, itemId: string, apply: boolean,
): AcpRewindRequest | null {
  const users = chat.items.slice(chat.transcriptStart).filter((item): item is UserItem => item.type === "user");
  const index = users.findIndex((item) => item.id === itemId);
  if (index < 0) return null;
  return {
    messages: users.slice(Math.max(0, index - 1)).map(projectBlocks),
    hasPrevious: index > 0,
    apply,
  };
}
