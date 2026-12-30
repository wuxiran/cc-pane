// agent-chat 输入区：草稿/发送历史/斜杠命令/@引用 全部自持。
// 从 AgentChatTabContent 拆出（行数棘轮）；附件摄取（对话框/粘贴/拖放）在
// useComposerAttachments hook。发送块组装（text/image/resource_link）也在这里
// ——父组件只提供会话身份与相位。
import { useCallback, useMemo, useRef, type ReactNode } from "react";
import { ArrowUp, RotateCw, Square } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { AcpAvailableCommand, AcpChatPhase, AcpUsage } from "@/types/agentChat";
import { screenshotService } from "@/services/screenshotService";
import ChatAttachmentList from "./ChatAttachmentList";
import { agentChatService } from "@/services/agentChatService";
import { isTauriRuntime } from "@/services/runtime";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { acquireChatDraft, isChatDraftCurrent, useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import { detectAppPlatform } from "@/utils/workspaceLaunch";
import { handleErrorSilent } from "@/utils/errorHandler";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { buildPromptBlocks } from "./chatPrompt";
import { submitReservedPrompt } from "./submitReservedPrompt";
import { sendQueuedNow, shouldQueue } from "./chatQueue";
import ChatQueueList from "./ChatQueueList";
import { useChatQueueStore } from "@/stores/useChatQueueStore";
import { useComposerAttachments } from "./useComposerAttachments";
import { readClipboardText } from "@/components/panes/terminalClipboard";
import ChatVoiceButton from "./ChatVoiceButton";
import ContextUsageRing from "./ContextUsageRing";
import ChatAddMenu from "./ChatAddMenu";
import ComposerSuggestionMenu from "./ComposerSuggestionMenu";
import { useComposerSuggestions, type ComposerSuggestion } from "./useComposerSuggestions";
import { selectMentions, useBotAskStore } from "@/stores/useBotAskStore";
import { buildBotAskText, mentionTokens, resolveBotRoute } from "./botMentions";
import { askBot } from "./botAskActions";
import BotAskCards from "./BotAskCards";
import { isSideCommand, submitSideCommand } from "./sideChat";
import SideChatStatus from "./SideChatStatus";
import type { OpenChatAttachment } from "./useChatFileActions";

export interface ChatComposerProps {
  chatId: string;
  cwd: string;
  phase: AcpChatPhase | undefined;
  generating: boolean;
  availableCommands: AcpAvailableCommand[];
  /** 发送前回调（父组件借此恢复吸底滚动）。 */
  onBeforeSend?: () => void;
  onOpenAttachment?: OpenChatAttachment;
  /** 底栏左侧的会话级选择器（模型/模式/权限），由父组件注入。 */
  toolbar?: ReactNode;
  /** 上下文用量（引擎不上报时为 null，不渲染环）。 */
  usage?: AcpUsage | null;
  /** 右侧面板窄版：外观与 CompactStartPage 的输入卡一致（不挂全局 composer 样式）。 */
  compact?: boolean;
  /** 输入卡正上方的附加条（右侧面板的改动条）。 */
  header?: ReactNode;
}

/**
 * 两套外观。compact 故意不挂 agent-chat-composer* 类：那组全局样式（含 540px 容器查询）
 * 是给窗格大输入框的，会把窄版的内边距、字号、按钮尺寸顶回去。
 */
const PANE_LOOK = {
  host: "agent-chat-composer px-5 pb-5 pt-3",
  column: "mx-auto flex w-full max-w-3xl flex-col gap-2",
  shell: "agent-chat-composer-shell rounded-3xl border bg-[var(--app-chat-composer-bg)] px-4 pb-3 pt-4",
  attachments: "mb-3",
  input: "agent-chat-composer-input min-h-[4.25rem] text-[length:var(--text-title)]",
  toolbar: "agent-chat-composer-toolbar mt-3 flex items-end justify-between gap-3",
  options: "agent-chat-composer-options flex min-w-0 flex-wrap items-center gap-1.5",
  actions: "agent-chat-composer-actions flex shrink-0 items-center gap-1.5",
  button: "h-8 w-8 rounded-full",
} as const;

const COMPACT_LOOK = {
  host: "px-3 pb-3 pt-1",
  column: "flex w-full flex-col gap-1.5",
  shell: "rounded-2xl border bg-[var(--app-sidebar)] px-3 pb-2 pt-2.5",
  attachments: "mb-2",
  input: "block min-h-11 px-1 text-[13px]",
  toolbar: "mt-1.5 flex items-center gap-1",
  options: "flex min-w-0 flex-1 items-center gap-0.5",
  // 会话选择器（模型/模式/权限）在窄栏里只许收缩截断，不许换行把输入卡撑高。
  controls: "flex min-w-0 flex-1 items-center gap-0.5 overflow-hidden [&>*]:min-w-0 [&_button]:h-7 [&_button]:px-1.5",
  actions: "flex shrink-0 items-center gap-0.5",
  button: "size-7 rounded-full",
} as const;

export default function ChatComposer({
  chatId,
  cwd,
  phase,
  generating,
  availableCommands,
  onBeforeSend,
  onOpenAttachment,
  toolbar,
  usage,
  compact = false,
  header,
}: ChatComposerProps) {
  const look = compact ? COMPACT_LOOK : PANE_LOOK;
  const { t } = useTranslation("panes");
  // 最后一条用户消息（重试上一轮用；从 store 取，重挂载不丢）。
  const lastUserMessage = useAgentChatStore((state) => {
    const chat = state.chats[chatId];
    if (chat?.rejectedPrompt) return chat.rejectedPrompt;
    const chatItems = chat?.items;
    if (!chatItems) return null;
    for (let index = chatItems.length - 1; index >= 0; index -= 1) {
      const item = chatItems[index];
      if (item.type === "user") return item;
    }
    return null;
  });
  // ACP promptCapabilities：image 缺省为 false（协议规定），不支持时图片不内嵌——有路径的转
  // resource_link，无路径图片先落盘，避免 agent 直接拒绝整条 prompt。
  const imageSupported = useAgentChatStore((state) => {
    const caps = state.chats[chatId]?.snapshot?.agentCapabilities as
      | { promptCapabilities?: { image?: boolean } }
      | undefined;
    return caps?.promptCapabilities?.image === true;
  });
  const submissionBlocked = useAgentChatStore((state) => {
    const chat = state.chats[chatId];
    return Boolean(chat?.pendingPrompt || chat?.setup?.pending || chat?.setup?.error
      || (chat?.snapshot && chat.snapshot.phase !== "ready"));
  });
  const draftToken = useMemo(() => acquireChatDraft(chatId), [chatId]);
  const draft = useAgentChatDraftStore((state) => state.drafts[chatId]?.text ?? "");
  const historyIndexRef = useRef<number | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const {
    attachments,
    clearAttachments,
    removeAttachment,
    dropHint,
    hostRef,
    attachFromDialog,
    attachFoldersFromDialog,
    attachDirectory,
    pushFileAttachment,
    attachClipboardFiles,
    attachClipboardImage,
  } = useComposerAttachments(chatId, imageSupported);

  const setDraft = useCallback(
    (value: string) => {
      useAgentChatDraftStore.getState().setText(chatId, draftToken, value);
    },
    [chatId, draftToken],
  );

  // `/` 命令 · `@` 引用文件 · `$` 使用技能：统一补全（发送仍是普通文本，@ 在 buildPromptBlocks 转 resource_link）。
  const suggestions = useComposerSuggestions({ chatId, draft, cwd, availableCommands });
  // `@Bot` / `@引擎`：选中补全时记下结构化提及；草稿含提及时整条交给 Bot，不发给当前会话。
  const mentions = useBotAskStore(selectMentions(chatId));
  const knownBots = useBotAskStore((state) => state.bots);
  const botRoute = useMemo(() => isSideCommand(draft) ? null : resolveBotRoute(draft.trim(), mentions, knownBots), [draft, mentions, knownBots]);
  const pickSuggestion = useCallback((item: ComposerSuggestion) => {
    setDraft(item.nextDraft);
    if (item.mention) useBotAskStore.getState().addMention(chatId, item.mention);
  }, [chatId, setDraft]);

  /** 手动把文本插到光标处（接管粘贴后，默认插入行为已被 preventDefault）。 */
  const insertTextAtCursor = useCallback(
    (text: string) => {
      const element = textareaRef.current;
      const start = element?.selectionStart ?? draft.length;
      const end = element?.selectionEnd ?? start;
      historyIndexRef.current = null;
      setDraft(draft.slice(0, start) + text + draft.slice(end));
      requestAnimationFrame(() => {
        element?.focus();
        const caret = start + text.length;
        element?.setSelectionRange(caret, caret);
      });
    },
    [draft, setDraft],
  );

  /** HTML5 拖放（web 部署兜底；桌面端由 hook 里的原生 onDragDropEvent 接管）：
   * 位图 File 没有路径，只能走内嵌/落盘。 */
  const handleDrop = useCallback(
    (event: React.DragEvent<HTMLElement>) => {
      const files = Array.from(event.dataTransfer?.files ?? []).filter((file) =>
        file.type.startsWith("image/"),
      );
      if (files.length === 0) return;
      event.preventDefault();
      for (const file of files) pushFileAttachment(file, "dropped.png");
    },
    [pushFileAttachment],
  );

  const handlePaste = useCallback(
    (event: React.ClipboardEvent<HTMLTextAreaElement>) => {
      // 截图/复制的位图会作为 image File 出现在网页剪贴板里，优先内嵌处理。
      const imageFiles = Array.from(event.clipboardData?.items ?? [])
        .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
        .map((item) => item.getAsFile())
        .filter((file): file is File => file !== null);
      if (imageFiles.length > 0) {
        event.preventDefault();
        for (const file of imageFiles) pushFileAttachment(file, "pasted.png");
        return;
      }
      // 资源管理器复制的文件走 CF_HDROP，网页层 clipboardData 看不到——接管
      // 粘贴问后端要文件清单；没有文件再手动插回文本（与终端粘贴同优先级）。
      if (!isTauriRuntime()) return;
      event.preventDefault();
      const text = event.clipboardData?.getData("text/plain") ?? "";
      void (async () => {
        const attached = await attachClipboardFiles();
        if (attached > 0) return;
        if (text) { insertTextAtCursor(text); return; }
        // 网页剪贴板里既没图也没字：WebKit 有时不把系统位图交给网页，问后端读一次。
        await attachClipboardImage();
      })();
    },
    [pushFileAttachment, attachClipboardFiles, attachClipboardImage, insertTextAtCursor],
  );

  /** macOS 的 Ctrl+V 不触发网页 paste（系统粘贴是 ⌘V），但终端里 Ctrl+V 贴图是习惯
   * （Claude Code 同款）：接管成「文件 → 位图 → 文字」读系统剪贴板。 */
  const pasteFromSystemClipboard = useCallback(async () => {
    if (await attachClipboardFiles() > 0) return;
    if (await attachClipboardImage()) return;
    const text = await readClipboardText(null);
    if (text) insertTextAtCursor(text);
  }, [attachClipboardFiles, attachClipboardImage, insertTextAtCursor]);

  /** 交给 Bot：插委托卡片，草稿清空；不占用当前会话（生成中也能发）。 */
  const sendToBot = useCallback(() => {
    if (!botRoute?.message) return;
    const excluded = mentionTokens(mentions, knownBots);
    const { text, skippedImages } = buildBotAskText(botRoute.message, attachments, cwd, excluded);
    askBot({ fromChatId: chatId, cwd, mention: botRoute.mention, text });
    if (skippedImages > 0) useAgentChatStore.getState().pushNotice(chatId, t("botAskImagesSkipped", { count: skippedImages }));
    useAgentChatDraftStore.getState().rememberSent(chatId, draftToken, draft.trim());
    setDraft("");
    clearAttachments();
    useBotAskStore.getState().clearMentions(chatId);
    historyIndexRef.current = null;
  }, [botRoute, mentions, knownBots, attachments, cwd, chatId, draftToken, draft, setDraft, clearAttachments, t]);

  /** 空闲时直接发；生成中排队，`steer` 则插进当前回合。 */
  const send = useCallback((steer = false) => {
    if (submitSideCommand({ chatId, cwd, draftToken, draft, attachments, excluded: mentionTokens(mentions, knownBots) })) return;
    if (botRoute) {
      sendToBot();
      return;
    }
    const text = draft.trim();
    if (!text && attachments.length === 0) return;

    const excluded = mentionTokens(mentions, knownBots);
    const blocks = buildPromptBlocks(text, attachments, cwd, excluded);
    const prompt = { text, attachments, promptBlocks: blocks };
    const queuedId = shouldQueue(chatId) ? useChatQueueStore.getState().enqueue(chatId, prompt, excluded) : null;
    const token = queuedId === null && phase === "ready" ? useAgentChatStore.getState().beginPrompt(chatId, prompt) : null;
    if (queuedId === null && token === null) return;

    setDraft("");
    clearAttachments();
    onBeforeSend?.();
    historyIndexRef.current = null;
    if (text) useAgentChatDraftStore.getState().rememberSent(chatId, draftToken, text);
    useBotAskStore.getState().clearMentions(chatId);
    if (token !== null) void submitReservedPrompt(chatId, token, blocks).catch((error) => handleErrorSilent(error, "submit acp prompt"));
    else if (queuedId !== null && steer) void sendQueuedNow(chatId, queuedId);
  }, [botRoute, sendToBot, draft, attachments, phase, chatId, cwd, draftToken, setDraft, clearAttachments, onBeforeSend, mentions, knownBots]);

  const recallHistory = useCallback(
    (direction: -1 | 1) => {
      const history = useAgentChatDraftStore.getState().drafts[chatId]?.sentHistory ?? [];
      if (history.length === 0) return false;
      // 引用、语音会在外部改草稿：和历史对不上就不算在翻历史，免得一按 ↓ 冲掉。
      const current = historyIndexRef.current !== null && history[historyIndexRef.current] === draft ? historyIndexRef.current : null;
      let next: number | null;
      if (direction === -1) {
        next = current === null ? history.length - 1 : Math.max(0, current - 1);
      } else if (current === null) {
        return false;
      } else if (current >= history.length - 1) {
        next = null;
      } else {
        next = current + 1;
      }
      historyIndexRef.current = next;
      setDraft(next === null ? "" : history[next]);
      return true;
    },
    [chatId, draft, setDraft],
  );

  const cancel = useCallback(() => {
    // 用户喊停：排队的消息留着，但不接着发。
    useChatQueueStore.getState().pause(chatId);
    void agentChatService.cancel(chatId).catch((error) => {
      handleErrorSilent(error, "cancel acp chat turn");
    });
  }, [chatId]);

  /** 重试上一轮：保留原始 blocks，包含仅附件消息以及发送时解析出的绝对引用。 */
  const retryLast = useCallback(() => {
    if (!lastUserMessage || phase !== "ready") return;
    const blocks = lastUserMessage.promptBlocks
      ?? buildPromptBlocks(lastUserMessage.text, lastUserMessage.attachments ?? [], cwd);
    if (blocks.length === 0) return;
    const token = useAgentChatStore.getState().beginPrompt(chatId, {
      text: lastUserMessage.text, attachments: lastUserMessage.attachments, promptBlocks: blocks,
    });
    if (token === null) return;
    onBeforeSend?.();
    void submitReservedPrompt(chatId, token, blocks).catch((error) => handleErrorSilent(error, "retry acp prompt"));
  }, [chatId, lastUserMessage, phase, onBeforeSend, cwd]);

  const platform = detectAppPlatform();
  const canCapture = platform === "macos" || platform === "windows";
  const hasContent = Boolean(draft.trim()) || attachments.length > 0;
  const canSend = botRoute ? Boolean(botRoute.message) : hasContent && (generating || (phase === "ready" && !submissionBlocked));
  const steerKey = platform === "macos" ? "⌘↵" : "Ctrl+Enter";
  const captureScreenshot = () => void screenshotService.trigger().catch((error) => {
    handleErrorSilent(error, "capture chat screenshot");
    if (isChatDraftCurrent(chatId, draftToken)) useAgentChatStore.getState().pushNotice(chatId, error instanceof Error ? error.message : String(error));
  });

  return (
    <div ref={hostRef} className={look.host} data-composer-look={compact ? "compact" : "pane"}>
      <div className={look.column}>
        <BotAskCards chatId={chatId} cwd={cwd} />
        <SideChatStatus chatId={chatId} />
        {header}
        <ChatQueueList chatId={chatId} cwd={cwd} generating={generating} />
        <ComposerSuggestionMenu
          items={suggestions.items}
          activeIndex={suggestions.index}
          onHover={suggestions.setIndex}
          onPick={pickSuggestion}
        />
        {suggestions.mentionPending !== null ? (
          <div className="px-1 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
            {t("agentChatMentionHint", { query: suggestions.mentionPending || "…" })}
          </div>
        ) : suggestions.skillPending !== null ? (
          <div className="px-1 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]" data-testid="composer-skill-hint">
            {suggestions.skillPending.loading
              ? t("agentChatSkillLoading")
              : t("agentChatSkillEmpty", { query: suggestions.skillPending.query })}
          </div>
        ) : botRoute && suggestions.items.length === 0 ? (
          <div className="px-1 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]" data-testid="composer-bot-route">
            {t(botRoute.message ? "agentChatBotRouteHint" : "agentChatBotRouteEmpty", { name: botRoute.mention.name })}
          </div>
        ) : null}
        <div
          data-drop-active={dropHint || undefined}
          className={`${look.shell} transition-[border-color,box-shadow] duration-[var(--dur)] ease-[var(--ease-out)] focus-within:border-[var(--app-text-tertiary)] ${
            dropHint
              ? "border-[var(--app-accent)] shadow-[0_0_0_3px_var(--app-active-bg)]"
              : "border-[var(--app-border)]"
          }`}
          onDrop={handleDrop}
          onDragOver={(event) => event.preventDefault()}
        >
          {attachments.length > 0 ? (
            <div className={look.attachments}><ChatAttachmentList attachments={attachments} onRemove={removeAttachment} onOpenAttachment={onOpenAttachment} /></div>
          ) : null}
          <textarea
            ref={textareaRef}
            data-pane-focus-target
            value={draft}
            onChange={(event) => {
              historyIndexRef.current = null;
              setDraft(event.target.value);
            }}
            onPaste={handlePaste}
            onKeyDown={(event) => {
              // 补全菜单打开时接管 ↑↓/Tab/Enter/Esc（输入法组字中的 Enter 不算）。
              if (suggestions.items.length > 0 && !event.nativeEvent.isComposing) {
                if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                  event.preventDefault();
                  suggestions.move(event.key === "ArrowDown" ? 1 : -1);
                  return;
                }
                if (event.key === "Tab" || event.key === "Enter") {
                  event.preventDefault();
                  pickSuggestion(suggestions.items[suggestions.index] ?? suggestions.items[0]);
                  return;
                }
                if (event.key === "Escape") {
                  event.preventDefault();
                  suggestions.dismiss();
                  return;
                }
              }
              if (
                isTauriRuntime() && detectAppPlatform() === "macos"
                && event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey
                && event.key.toLowerCase() === "v"
              ) {
                event.preventDefault();
                void pasteFromSystemClipboard();
                return;
              }
              if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                event.preventDefault();
                send(event.metaKey || event.ctrlKey);
                return;
              }
              // Esc 停止正在生成的这一轮（与 Claude Code 终端一致）。补全菜单打开时上面已经
              // 先拦下用来关菜单；输入法组字中的 Esc 是取消组字，不能当成停止。
              if (event.key === "Escape" && generating && !botRoute && !event.nativeEvent.isComposing) {
                event.preventDefault();
                cancel();
                return;
              }
              // Alt+↑：改最后一条排队消息。
              if (event.key === "ArrowUp" && event.altKey) {
                const last = useChatQueueStore.getState().queues[chatId]?.messages.filter((item) => item.status !== "steering").pop();
                if (last) {
                  event.preventDefault();
                  useChatQueueStore.getState().setEditing(chatId, { id: last.id, text: last.prompt.text });
                  return;
                }
              }
              // 输入历史：仅在光标位于首/末行时响应，避免抢占多行编辑。
              const target = event.currentTarget;
              if (
                event.key === "ArrowUp"
                && !target.value.slice(0, target.selectionStart).includes("\n")
              ) {
                if (recallHistory(-1)) event.preventDefault();
              } else if (
                event.key === "ArrowDown"
                && !target.value.slice(target.selectionEnd).includes("\n")
                && historyIndexRef.current !== null
              ) {
                if (recallHistory(1)) event.preventDefault();
              }
            }}
            placeholder={generating ? t("agentChatQueuePlaceholder", { key: steerKey }) : t("agentChatSendPlaceholder")}
            rows={2}
            className={`${look.input} max-h-48 w-full resize-none bg-transparent leading-relaxed text-[var(--app-text-primary)] outline-none placeholder:text-[var(--app-text-tertiary)]`}
          />
          <div className={look.toolbar}>
            <div className={look.options}>
              <ChatAddMenu chatId={chatId} cwd={cwd} phase={phase} generating={generating} blocked={submissionBlocked}
                onFiles={attachFromDialog} onFolders={attachFoldersFromDialog} onProject={() => attachDirectory(cwd)}
                onCapture={isTauriRuntime() && canCapture ? captureScreenshot : undefined} />
              {/* 截图只走「+」菜单（两种外观一致），底栏保持一行。 */}
              {compact && toolbar ? <div className={COMPACT_LOOK.controls}>{toolbar}</div> : toolbar}
            </div>
            <div className={look.actions}>
              {usage ? <ContextUsageRing usage={usage} /> : null}
              {lastUserMessage && !generating ? (
                <IconTooltipButton
                  label={t("agentChatRetry")}
                  disabled={phase !== "ready" || submissionBlocked}
                  className={look.button}
                  onClick={retryLast}
                >
                  <RotateCw className="h-3.5 w-3.5" />
                </IconTooltipButton>
              ) : null}
              <ChatVoiceButton
                chatId={chatId}
                variant="ghost"
                sizeClass={look.button}
                onText={(text) => useAgentChatDraftStore.getState().appendText(chatId, draftToken, text)}
              />
              {generating && !botRoute ? (
                <IconTooltipButton
                  label={t("agentChatStop")}
                  kbd="Esc"
                  className={`${look.button} bg-[var(--app-text-primary)] text-[var(--app-panel-bg)] hover:bg-[var(--app-text-primary)] hover:text-[var(--app-panel-bg)] hover:opacity-85`}
                  onClick={cancel}
                >
                  <Square className="h-3 w-3 fill-current" />
                </IconTooltipButton>
              ) : null}
              {!generating || botRoute || hasContent ? (
                <IconTooltipButton
                  label={t(generating && !botRoute ? "agentChatQueueAdd" : "agentChatSend")}
                  kbd="Enter"
                  disabled={!canSend}
                  className={`${look.button} bg-[var(--app-text-primary)] text-[var(--app-panel-bg)] hover:bg-[var(--app-text-primary)] hover:text-[var(--app-panel-bg)] hover:opacity-85 disabled:opacity-30`}
                  onClick={() => send()}
                >
                  <ArrowUp className="h-4 w-4" strokeWidth={2.5} />
                </IconTooltipButton>
              ) : null}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
