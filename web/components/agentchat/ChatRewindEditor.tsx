// 用户气泡上的「从这里编辑」：入口按钮与就地编辑框。流程在 chatRewind.ts。
import { useEffect, useId } from "react";
import { Loader2, Pencil } from "lucide-react";
import { useTranslation } from "react-i18next";
import "@/i18n/chatRewindResources";
import { Button } from "@/components/ui/button";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { useAgentChatRemoteStore } from "@/stores/useAgentChatRemoteStore";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useChatRewindStore, type ChatRewindEdit } from "@/stores/useChatRewindStore";
import { isImeKeyEvent } from "@/utils/imeKey";
import ChatAttachmentList from "./ChatAttachmentList";
import { canEditFromHere, openRewindEdit, refreshRewindPlan, submitRewindEdit } from "./chatRewind";
import { composeEditedPrompt, type UserItem } from "./chatRewindMessage";
import type { OpenChatAttachment } from "./useChatFileActions";

const LISTED_FILES = 5;
const NOTE = "text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]";

function useCanEdit(chatId: string): boolean {
  useAgentChatRemoteStore((state) => state.targets[chatId]);
  return useAgentChatStore((state) => canEditFromHere(chatId, state.chats[chatId]));
}

export function useIsRewinding(chatId: string, itemId: string): boolean {
  return useChatRewindStore((state) => state.edits[chatId]?.itemId === itemId);
}

export function ChatRewindButton({ chatId, item, cwd }: { chatId: string; item: UserItem; cwd: string }) {
  const { t } = useTranslation("chatRewind");
  const available = useCanEdit(chatId);
  if (!available || !cwd) return null;
  return (
    <IconTooltipButton
      label={t("edit")}
      className="opacity-0 transition-opacity focus-visible:opacity-100 group-hover:opacity-100"
      onClick={() => openRewindEdit(chatId, item, cwd)}
    >
      <Pencil className="h-3 w-3" />
    </IconTooltipButton>
  );
}

function FileChoice({ edit, onChange }: { edit: ChatRewindEdit; onChange: (restoreFiles: boolean) => void }) {
  const { t } = useTranslation("chatRewind");
  const name = useId();
  const files = edit.files?.files ?? [];
  const rest = files.length - LISTED_FILES;
  return (
    <fieldset className="flex flex-col gap-1 text-[length:var(--text-small)] text-[var(--app-text-secondary)]" disabled={edit.running}>
      <legend className="sr-only">{t("files")}</legend>
      <div className="flex flex-wrap gap-x-4 gap-y-1">
        {([false, true] as const).map((restore) => (
          <label key={String(restore)} className="flex items-center gap-1.5">
            <input type="radio" name={name} checked={edit.restoreFiles === restore} onChange={() => onChange(restore)} />
            {t(restore ? "restoreFiles" : "keepFiles")}
          </label>
        ))}
      </div>
      {edit.restoreFiles ? (
        <div role="alert" className="text-[length:var(--text-caption)] text-[var(--app-status-warning)]">
          <p>{t("restoreWarning", { count: files.length })}</p>
          <p className="break-all" title={files.map((file) => file.path).join("\n")}>
            {files.slice(0, LISTED_FILES).map((file) => file.path).join(", ")}
            {rest > 0 ? ` ${t("moreFiles", { count: rest })}` : ""}
          </p>
        </div>
      ) : null}
    </fieldset>
  );
}

export default function ChatRewindEditor({ chatId, cwd, onOpenAttachment }: { chatId: string; cwd: string; onOpenAttachment?: OpenChatAttachment }) {
  const { t } = useTranslation("chatRewind");
  const edit = useChatRewindStore((state) => state.edits[chatId]);
  const idle = useCanEdit(chatId);
  const first = useAgentChatStore((state) => {
    const items = state.chats[chatId]?.items ?? [];
    const index = items.findIndex((item) => item.id === edit?.itemId);
    return !items.slice(0, Math.max(0, index)).some((item) => item.type === "user" || item.type === "assistant");
  });
  const itemId = edit?.itemId;
  useEffect(() => {
    if (itemId && idle) void refreshRewindPlan(chatId);
  }, [chatId, itemId, idle]);
  if (!edit) return null;

  const { patch, close } = useChatRewindStore.getState();
  const ready = idle && !edit.running && edit.plan !== "checking" && composeEditedPrompt(edit.original, edit.text, cwd) !== null;
  const cancel = () => { if (!edit.running) close(chatId); };
  const unchecked = edit.plan === "failed";
  const submit = () => {
    if (!ready) return;
    if (unchecked) void refreshRewindPlan(chatId);
    else void submitRewindEdit(chatId, cwd);
  };
  const restart = edit.plan === "restart";
  const action = edit.restoreFiles ? (restart ? "restoreRestartSend" : "restoreSend") : restart ? "restartSend" : "send";
  return (
    <div className="agent-chat-turn-user flex min-w-0 flex-col items-end gap-1" data-testid="chat-rewind-editor">
      {edit.original.attachments.length > 0 ? (
        <ChatAttachmentList attachments={edit.original.attachments} align="end" onOpenAttachment={onOpenAttachment} />
      ) : null}
      <div className="agent-chat-user-message flex w-full max-w-[85%] flex-col gap-2 rounded-3xl px-5 py-3">
        <textarea
          autoFocus
          aria-label={t("input")}
          value={edit.text}
          rows={Math.min(12, edit.text.split("\n").length + 1)}
          readOnly={edit.running}
          className="w-full resize-none bg-transparent leading-relaxed text-[var(--app-text-primary)] outline-none"
          onChange={(event) => patch(chatId, edit.token, { text: event.target.value })}
          onKeyDown={(event) => {
            if (isImeKeyEvent(event)) return;
            if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              submit();
            } else if (event.key === "Escape") {
              event.preventDefault();
              event.stopPropagation();
              cancel();
            }
          }}
        />
        {edit.original.lostAttachments.length > 0 ? (
          <p className="text-[length:var(--text-caption)] text-[var(--app-status-warning)]">
            {t("lostAttachments", { names: edit.original.lostAttachments.join(", ") })}
          </p>
        ) : null}
        {unchecked ? null : <p className={NOTE}>
          {edit.plan === "checking" ? t("checking") : t(!restart ? "nativeNote" : first ? "restartFirstNote" : "restartNote")}
        </p>}
        {edit.files ? <FileChoice edit={edit} onChange={(restoreFiles) => patch(chatId, edit.token, { restoreFiles })} /> : null}
        {edit.filesRestored ? <p role="status" className={NOTE}>{t("filesRestored")}</p> : null}
        {edit.error ? <p role="alert" className="break-words text-[length:var(--text-caption)] text-[var(--app-status-danger)]">{edit.error}</p> : null}
        <div className="flex justify-end gap-2">
          <Button type="button" size="sm" variant="ghost" disabled={edit.running} onClick={cancel}>{t("cancel")}</Button>
          <Button type="button" size="sm" variant={edit.restoreFiles ? "destructive" : "default"} disabled={!ready} onClick={submit}>
            {edit.running ? <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" /> : null}
            {t(edit.running ? "working" : unchecked ? "recheck" : action)}
          </Button>
        </div>
      </div>
    </div>
  );
}
