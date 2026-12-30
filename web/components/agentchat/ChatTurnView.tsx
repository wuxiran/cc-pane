// Agent replies use a reading column; metadata stays quiet below the content.
import { Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { AcpPlanEntry } from "@/types/agentChat";
import type { OpenChatAttachment } from "./useChatFileActions";
import type { ChatTurn } from "./chatTurns";
import AssistantBlockView from "./AssistantBlocks";
import { CopyButton, ItemView } from "./ChatItems";
import ReadAloudButton from "./ReadAloudButton";
import { ChatRewindButton, default as ChatRewindEditor, useIsRewinding } from "./ChatRewindEditor";

export function formatClock(at: number): string {
  return new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

function TimeStamp({ at, className }: { at: number; className?: string }) {
  return (
    <time
      dateTime={new Date(at).toISOString()}
      title={new Date(at).toLocaleString()}
      className={`tabular-nums text-[length:var(--text-caption)] text-[var(--app-text-tertiary)] ${className ?? ""}`}
    >
      {formatClock(at)}
    </time>
  );
}

export interface ChatTurnViewProps {
  turn: ChatTurn;
  engineLabel: string;
  /** 会话正在生成且这是最后一个回合。 */
  streaming: boolean;
  chatId: string;
  /** 会话工作目录：正文里相对图片路径的解析基准。 */
  cwd?: string;
  onOpenLocation: (path: string, line?: number) => void;
  onOpenAttachment?: OpenChatAttachment;
  onPlanToTodo: (entries: AcpPlanEntry[]) => void;
  expandAllSignal?: { seq: number; expanded: boolean };
}

export default function ChatTurnView({
  turn,
  engineLabel,
  streaming,
  chatId,
  cwd,
  onOpenLocation,
  onOpenAttachment,
  onPlanToTodo,
  expandAllSignal,
}: ChatTurnViewProps) {
  const { t } = useTranslation("panes");
  const rewinding = useIsRewinding(chatId, turn.id);

  if (turn.kind === "user") {
    if (rewinding) return <ChatRewindEditor chatId={chatId} cwd={cwd ?? ""} onOpenAttachment={onOpenAttachment} />;
    return (
      <div className="agent-chat-turn-user group flex min-w-0 flex-col items-end gap-1" data-testid="chat-turn-user">
        <ItemView item={turn.item} onPlanToTodo={onPlanToTodo} onOpenAttachment={onOpenAttachment} />
        <span className="flex items-center gap-1.5">
          {turn.item.origin && (
            <span className="text-[length:var(--text-micro)] text-[var(--app-text-muted)]" data-testid="chat-turn-user-origin">
              {turn.item.origin === "im" ? `📱 ${t("agentChatFromIm")}` : t("agentChatFromChat")}
            </span>
          )}
          <ChatRewindButton chatId={chatId} item={turn.item} cwd={cwd ?? ""} />
          <TimeStamp at={turn.at} className="pr-1" />
        </span>
      </div>
    );
  }

  if (turn.kind === "notice") {
    return <ItemView item={turn.item} onPlanToTodo={onPlanToTodo} onOpenAttachment={onOpenAttachment} />;
  }

  const blocks = turn.blocks;
  const replyText = blocks.flatMap((block) => block.kind === "text" ? [block.item.text] : []).join("\n\n");
  const lastBlock = blocks[blocks.length - 1];
  // 思考块 / 子 agent 块流式时自带状态行，不再叠一个"正在生成"。
  const showGenerating =
    streaming && lastBlock?.kind !== "thought" && lastBlock?.kind !== "subagent";

  return (
    <div className="agent-chat-turn-assistant group min-w-0" data-testid="chat-turn-assistant">
      <span className="sr-only">{engineLabel}</span>
      <div className="flex min-w-0 flex-col gap-4">
        {blocks.map((block, index) => (
          <AssistantBlockView
            key={block.kind === "tools" || block.kind === "subagent" ? block.id : block.item.id}
            block={block}
            streaming={streaming && index === blocks.length - 1}
            chatId={chatId}
            cwd={cwd}
            onOpenLocation={onOpenLocation}
            onOpenAttachment={onOpenAttachment}
            onPlanToTodo={onPlanToTodo}
            expandAllSignal={expandAllSignal}
            showCopyAction={false}
          />
        ))}
        {showGenerating ? (
          <div className="flex items-center gap-1.5 text-xs text-[var(--app-text-tertiary)]">
            <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
            {t("agentChatGenerating")}
          </div>
        ) : null}
      </div>
      <div className="agent-chat-turn-meta mt-3 flex min-h-7 items-center gap-3">
        {replyText ? <CopyButton text={replyText} label={t("agentChatCopy")} /> : null}
        {replyText && !streaming ? <ReadAloudButton chatId={chatId} turnId={turn.id} text={replyText} /> : null}
        <TimeStamp at={turn.at} />
      </div>
    </div>
  );
}
