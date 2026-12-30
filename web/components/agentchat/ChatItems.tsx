// agent-chat 单条目渲染（用户气泡/图片/plan/notice）与头部小选择器。
// 从 AgentChatTabContent 拆出（行数棘轮），纯展示层：状态与动作全部经 props 注入。
// assistant 正文、思考块、工具组在 ChatTurnView 里按回合承载，不在这里。
import { useMemo, useState, type ReactNode } from "react";
import { Check, ChevronDown, Copy, ImageIcon, ListTodo } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import type { AcpPlanEntry, AgentChatItem } from "@/types/agentChat";
import { handleErrorSilent } from "@/utils/errorHandler";
import ChatAttachmentList from "./ChatAttachmentList";
import ChatHandoffDivider from "./ChatHandoffDivider";
import type { OpenChatAttachment } from "./useChatFileActions";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";

export function CopyButton({ text, label }: { text: string; label: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <Tooltip><TooltipTrigger asChild><button
      type="button"
      aria-label={label}
      className="agent-chat-copy rounded-md p-1 text-[var(--app-text-tertiary)] opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100 focus-visible:outline focus-visible:outline-1 focus-visible:outline-[var(--app-accent)] hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)]"
      onClick={() => {
        void navigator.clipboard
          .writeText(text)
          .then(() => {
            setCopied(true);
            setTimeout(() => setCopied(false), 1200);
          })
          .catch((error) => handleErrorSilent(error, "copy chat message"));
      }}
    >
      {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
    </button></TooltipTrigger><TooltipContent>{label}</TooltipContent></Tooltip>
  );
}

/** 消息右键复制：复制动作的一等入口（assistant 悬停按钮之外的兜底）。 */
export function MessageCopyContextMenu({ text, children }: { text: string; children: ReactNode }) {
  const { t } = useTranslation("panes");
  if (!text) return <>{children}</>;
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>{children}</ContextMenuTrigger>
      <ContextMenuContent className="w-40">
        <ContextMenuItem
          onSelect={() => {
            void navigator.clipboard
              .writeText(text)
              .catch((error) => handleErrorSilent(error, "copy chat message"));
          }}
        >
          <Copy size={14} /> {t("agentChatCopy")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}

export interface ItemViewProps {
  item: AgentChatItem;
  onPlanToTodo: (entries: AcpPlanEntry[]) => void;
  onOpenAttachment?: OpenChatAttachment;
}

export function ItemView({ item, onPlanToTodo, onOpenAttachment }: ItemViewProps) {
  const { t } = useTranslation("panes");
  switch (item.type) {
    case "user":
      return (
        <MessageCopyContextMenu text={item.text ?? ""}>
          {/* w-full：父级是 items-end 的 fit-content 列，不撑满的话子级
              max-w-[85%] 会相对"内容自身宽度"算，短消息被挤成多行。 */}
          <div className="flex w-full flex-col items-end gap-1">
            {item.attachments && item.attachments.length > 0 ? (
              <ChatAttachmentList attachments={item.attachments} align="end" onOpenAttachment={onOpenAttachment} />
            ) : item.attachmentLabels && item.attachmentLabels.length > 0 ? (
              <div className="flex flex-wrap justify-end gap-1">
                {item.attachmentLabels.map((label, index) => (
                  <span
                    key={index}
                    className="flex items-center gap-1 rounded border border-[var(--app-border)] px-1.5 py-0.5 text-[length:var(--text-caption)] text-[var(--app-icon-inactive)]"
                  >
                    <ImageIcon className="h-3 w-3" /> {label}
                  </span>
                ))}
              </div>
            ) : null}
            {item.text ? (
              <div data-chat-find-id={item.id} className="agent-chat-user-message max-w-[85%] rounded-3xl px-5 py-3 whitespace-pre-wrap break-words">
                {item.text}
              </div>
            ) : null}
          </div>
        </MessageCopyContextMenu>
      );
    case "image":
      return <ImageItem item={item} onOpenAttachment={onOpenAttachment} />;
    case "plan":
      return (
        <div className="rounded-lg border border-[var(--app-border)] bg-[var(--app-overlay)] px-2.5 py-1.5 shadow-sm">
          <div className="flex items-center gap-1.5 text-xs font-medium text-[var(--app-icon-inactive)]">
            <ListTodo className="h-3.5 w-3.5" /> {t("agentChatPlanTitle")}
            <span className="flex-1" />
            <button
              type="button"
              className="rounded border border-[var(--app-border)] px-1.5 py-0.5 text-[length:var(--text-micro)] transition-colors hover:bg-[var(--app-hover)]"
              onClick={() => onPlanToTodo(item.entries)}
            >
              {t("agentChatPlanToTodo")}
            </button>
          </div>
          <ul className="mt-1 flex flex-col gap-0.5">
            {item.entries.map((entry, index) => (
              <li key={index} className="flex items-start gap-1.5 text-xs">
                <span
                  className={
                    entry.status === "completed"
                      ? "text-[var(--app-status-success)]"
                      : entry.status === "in_progress"
                        ? "text-[var(--app-status-warning)]"
                        : "text-[var(--app-icon-inactive)]"
                  }
                >
                  {entry.status === "completed" ? "✓" : entry.status === "in_progress" ? "▸" : "○"}
                </span>
                <span
                  data-chat-find-id={item.id}
                  className={
                    entry.status === "completed"
                      ? "line-through text-[var(--app-icon-inactive)]"
                      : ""
                  }
                >
                  {entry.content}
                </span>
              </li>
            ))}
          </ul>
        </div>
      );
    case "notice":
      if (item.handoff) return <ChatHandoffDivider handoff={item.handoff} text={item.text} />;
      if (item.divider) {
        return (
          <div
            role="separator"
            data-testid="chat-transcript-divider"
            className="flex items-center gap-3 text-[length:var(--text-caption)] text-[var(--app-icon-inactive)]"
          >
            <span className="h-px flex-1 bg-[var(--app-border)]" aria-hidden="true" />
            <span data-chat-find-id={item.id} className="shrink-0">{item.text}</span>
            <span className="h-px flex-1 bg-[var(--app-border)]" aria-hidden="true" />
          </div>
        );
      }
      return (
        <div data-chat-find-id={item.id} className="text-center text-[length:var(--text-caption)] text-[var(--app-icon-inactive)] break-all">
          {item.text}
        </div>
      );
    default:
      return null;
  }
}

function ImageItem({ item, onOpenAttachment }: { item: Extract<AgentChatItem, { type: "image" }>; onOpenAttachment?: OpenChatAttachment }) {
  const attachments = useMemo(() => [{ name: "agent-output", mimeType: item.mimeType, data: item.data, kind: "image" as const }], [item.mimeType, item.data]);
  return <ChatAttachmentList attachments={attachments} onOpenAttachment={onOpenAttachment} />;
}

/** 会话级小型选择器（模式/模型共用，放 composer 底栏）：显示当前项，下拉列出可选项。 */
export function HeaderSelect({
  items,
  currentId,
  onSelect,
  icon,
}: {
  items: { id: string; label: string; description?: string }[];
  currentId?: string;
  onSelect: (id: string) => void;
  icon?: ReactNode;
}) {
  const current = items.find((item) => item.id === currentId);
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          className="flex h-7 min-w-0 items-center gap-1 rounded-md border border-transparent px-2 text-xs text-[var(--app-text-secondary)] transition-colors hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)]"
        >
          {icon}
          <span className="max-w-40 truncate">{current?.label ?? currentId ?? "…"}</span>
          <ChevronDown className="h-3 w-3 shrink-0 opacity-70" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-56">
        {items.map((item) => (
          <DropdownMenuItem
            key={item.id}
            title={item.description}
            onSelect={() => onSelect(item.id)}
          >
            <span className="flex-1 truncate">{item.label}</span>
            {item.id === currentId ? <Check className="h-3.5 w-3.5" /> : null}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
