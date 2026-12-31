// 右侧面板窄版启动页：中间一句问话（项目名可点，换项目），底部输入框。
// 卡片里左边权限、右边引擎/模型/语音/发送；项目只在问话里出现一次，不再重复挂条。
// 控件本身由 EnginePicker 传入，这里只管排版——和窗格启动页共用同一套状态与行为。
import type { ClipboardEventHandler, ReactElement, ReactNode, RefObject } from "react";
import { FolderOpen } from "lucide-react";
import logoUrl from "@/assets/logo.svg";
import { useTranslation } from "react-i18next";
import { isImeKeyEvent } from "@/utils/imeKey";

interface CompactStartPageProps {
  projectName: string | null;
  cwd: string;
  busy: boolean;
  /** 用给定触发器包一个换项目菜单。 */
  projectMenu: (trigger: ReactElement) => ReactNode;
  draft: string;
  onDraft: (value: string) => void;
  onSubmit: () => void;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  onPaste?: ClipboardEventHandler<HTMLTextAreaElement>;
  /** 附件 chip（与会话内输入区共用 ChatAttachmentList），挂在输入框上方。 */
  attachments?: ReactNode;
  placeholder: string;
  permissionMenu: ReactNode;
  engineMenu: ReactNode;
  modelMenu: ReactNode;
  voiceButton: ReactNode;
  sendButton: ReactNode;
  notice: string | null;
  error: string | null;
}

export default function CompactStartPage({
  projectName, cwd, busy, projectMenu, draft, onDraft, onSubmit, textareaRef, onPaste, attachments, placeholder,
  permissionMenu, engineMenu, modelMenu, voiceButton, sendButton, notice, error,
}: CompactStartPageProps) {
  const { t } = useTranslation("panes");
  return (
    <div className="agent-chat-start-page flex h-full flex-col px-3 pb-3" data-testid="compact-start-page">
      <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-4 px-4 text-center">
        <img src={logoUrl} alt="" aria-hidden="true" draggable={false} className="size-9 rounded-lg" />
        {cwd && projectName ? (
          <h2 className="text-[17px] font-normal leading-snug text-[var(--app-text-primary)]">
            {t("agentChatHeroBefore")}
            {projectMenu(
              <button
                type="button"
                title={cwd}
                disabled={busy}
                className="underline decoration-[var(--app-text-tertiary)] decoration-dotted decoration-1 underline-offset-4 transition-colors hover:decoration-[var(--app-text-primary)]"
              >
                {projectName}
              </button>,
            )}
            {t("agentChatHeroAfter")}
          </h2>
        ) : (
          <>
            <p className="max-w-64 text-sm text-[var(--app-text-tertiary)]">{t("agentChatNoProject")}</p>
            {projectMenu(
              <button
                type="button"
                className="flex items-center gap-2 rounded-full border border-[var(--app-border)] px-3.5 py-1.5 text-xs text-[var(--app-text-secondary)] transition-colors hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)]"
              >
                <FolderOpen className="size-3.5" /> {t("agentChatPickCwd")}
              </button>,
            )}
          </>
        )}
      </div>

      {notice && <p role="status" className="mb-2 px-1 text-xs text-[var(--app-text-tertiary)]">{notice}</p>}
      {error && (
        <div className="mb-2 whitespace-pre-wrap break-all rounded-lg border border-[var(--app-status-danger-border)] bg-[var(--app-status-danger-bg)] px-3 py-2 text-xs text-[var(--app-status-danger)]">
          {error}
        </div>
      )}

      {/* 不挂 agent-chat-start-composer：那组全局样式是给窗格大启动页的（外框底色 + 112px 输入高度）。 */}
      <div className="rounded-2xl border border-[var(--app-border)] bg-[var(--app-sidebar)] px-3 pb-2 pt-2.5 transition-[border-color] duration-[var(--dur)] focus-within:border-[var(--app-text-tertiary)]">
        {attachments}
        <textarea
          ref={textareaRef}
          data-pane-focus-target
          value={draft}
          onChange={(event) => onDraft(event.target.value)}
          onPaste={onPaste}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey && !isImeKeyEvent(event)) {
              event.preventDefault();
              onSubmit();
            }
          }}
          placeholder={placeholder}
          rows={2}
          className="block max-h-48 min-h-11 w-full resize-none bg-transparent px-1 text-[13px] leading-relaxed text-[var(--app-text-primary)] outline-none placeholder:text-[var(--app-text-tertiary)]"
        />
        <div className="mt-1.5 flex items-center gap-1">
          <div className="shrink-0">{permissionMenu}</div>
          <span className="min-w-0 flex-1" />
          <div className="flex min-w-0 items-center gap-0.5 overflow-hidden [&>*]:min-w-0">
            {engineMenu}
            {modelMenu}
          </div>
          <div className="flex shrink-0 items-center gap-0.5">
            {voiceButton}
            <div className={`transition-opacity [&_button]:size-7 ${draft.trim() ? "" : "opacity-35"}`}>{sendButton}</div>
          </div>
        </div>
      </div>
    </div>
  );
}
