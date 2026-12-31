import "@/i18n/codexIntegrationResources";
import "@/i18n/sideChatResources";
import { useLayoutEffect, useRef, useState } from "react";
import { MessageCircleQuestion, Quote, Send } from "lucide-react";
import { useTranslation } from "react-i18next";
import { appendQuoteToDraft, focusComposerIn, quoteBlock } from "./chatCite";
import { startSideChat } from "./sideChat";
import type { TranscriptSelectionAnchor } from "./useTranscriptSelection";

const BUTTON = "flex items-center gap-1 whitespace-nowrap rounded px-1.5 py-1 transition-colors hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)]";
const EDGE = 4;

/** 选中 transcript 文本后在选区旁浮出的工具条：引用、侧边对话、交给 Codex 桌面。 */
export default function ChatSelectionToolbar({ chatId, cwd, anchor, compact = false, canCompose, onDismiss, onHandoff }: {
  chatId: string;
  cwd: string;
  anchor: TranscriptSelectionAnchor | null;
  /** 右侧面板窄版：Codex 按钮只留图标。 */
  compact?: boolean;
  /** 会话已结束时没有输入框，不提供引用和侧边对话。 */
  canCompose: boolean;
  onDismiss: () => void;
  onHandoff?: (text: string) => void;
}) {
  const { t } = useTranslation("sideChat");
  const { t: codexT } = useTranslation("codexIntegration");
  const ref = useRef<HTMLDivElement | null>(null);
  const [left, setLeft] = useState(0);
  const anchorLeft = anchor?.left ?? 0;
  const visible = Boolean(anchor) && (canCompose || Boolean(onHandoff));
  // 工具条比单个按钮宽：量完再夹进容器，窄栏里不出界。
  useLayoutEffect(() => {
    const half = (ref.current?.offsetWidth ?? 0) / 2;
    const host = ref.current?.parentElement?.clientWidth ?? 0;
    setLeft(host ? Math.max(half + EDGE, Math.min(anchorLeft, host - half - EDGE)) : anchorLeft);
  }, [anchorLeft, visible, canCompose, compact]);
  if (!anchor || !visible) return null;
  const run = (action: (text: string) => void) => () => {
    const { text } = anchor;
    window.getSelection()?.removeAllRanges();
    onDismiss();
    action(text);
  };
  const cite = (text: string) => {
    const shell = ref.current?.closest(".agent-chat-shell");
    if (appendQuoteToDraft(chatId, text)) focusComposerIn(shell);
  };
  return (
    <div
      ref={ref}
      role="toolbar"
      aria-label={t("selectionToolbar")}
      data-testid="chat-selection-toolbar"
      className="absolute z-20 flex w-max -translate-x-1/2 items-center rounded-md border border-[var(--app-border)] bg-[var(--app-overlay)] p-0.5 text-xs text-[var(--app-text-secondary)] shadow-md"
      style={{ top: anchor.top, left }}
      // 按下时不让按钮抢走选区。
      onMouseDown={(event) => event.preventDefault()}
    >
      {canCompose ? (
        <>
          <button type="button" className={BUTTON} onClick={run(cite)}><Quote className="size-3.5" />{t("cite")}</button>
          <button type="button" className={BUTTON} onClick={run((text) => void startSideChat({ parentId: chatId, cwd, draft: quoteBlock(text) }))}>
            <MessageCircleQuestion className="size-3.5" />{t("ask")}
          </button>
        </>
      ) : null}
      {onHandoff ? (
        <button type="button" className={BUTTON} aria-label={codexT("handoffSelection")} title={compact ? codexT("handoffSelection") : undefined} onClick={run(onHandoff)}>
          <Send className="size-3.5" />{compact ? null : codexT("handoffSelection")}
        </button>
      ) : null}
    </div>
  );
}
