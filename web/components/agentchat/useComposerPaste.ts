// 输入框的粘贴：位图 / 系统文件清单 / 文字，长文字转成文件附件。从 ChatComposer 拆出（行数棘轮）。
import { useCallback, type ClipboardEvent, type KeyboardEvent, type RefObject } from "react";
import { readClipboardText } from "@/components/panes/terminalClipboard";
import { isTauriRuntime } from "@/services/runtime";
import { screenshotService } from "@/services/screenshotService";
import { useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import { getAgentChatRemoteTarget } from "@/stores/useAgentChatRemoteStore";
import { handleErrorSilent } from "@/utils/errorHandler";
import { detectAppPlatform } from "@/utils/workspaceLaunch";
import { isAppModKey } from "./chatShortcutKeys";
import type { ComposerAttachmentsApi } from "./useComposerAttachments";

export const LONG_PASTE_BYTES = 32 * 1024;

export function isLongPaste(text: string): boolean {
  if (text.length >= LONG_PASTE_BYTES) return true;
  // UTF-8 每个 UTF-16 单元最多 3 字节，短文本不必编码。
  return text.length * 3 >= LONG_PASTE_BYTES && new TextEncoder().encode(text).length >= LONG_PASTE_BYTES;
}

type Attachments = Pick<ComposerAttachmentsApi, "pushFileAttachment" | "attachClipboardFiles" | "attachClipboardImage" | "attachPaths">;

export function useComposerPaste({ chatId, draftToken, textareaRef, onEdit, attachments }: {
  chatId: string;
  draftToken: number;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  onEdit: () => void;
  attachments: Attachments;
}) {
  const { pushFileAttachment, attachClipboardFiles, attachClipboardImage, attachPaths } = attachments;

  /** 手动把文本插到光标处（接管粘贴后，默认插入行为已被 preventDefault）。
   * 读剪贴板和落盘都是异步的，期间用户可能又打了字：草稿和光标都取当下的值。 */
  const insertText = useCallback((text: string) => {
    const element = textareaRef.current;
    const draft = useAgentChatDraftStore.getState().drafts[chatId]?.text ?? "";
    const start = element?.selectionStart ?? draft.length;
    const end = element?.selectionEnd ?? start;
    onEdit();
    useAgentChatDraftStore.getState().setText(chatId, draftToken, draft.slice(0, start) + text + draft.slice(end));
    requestAnimationFrame(() => {
      element?.focus();
      const caret = start + text.length;
      element?.setSelectionRange(caret, caret);
    });
  }, [chatId, draftToken, onEdit, textareaRef]);

  const pasteText = useCallback(async (text: string) => {
    // 远程会话的 agent 读不到本机文件，只能内联。
    if (isLongPaste(text) && !getAgentChatRemoteTarget(chatId)) {
      try {
        const path = await screenshotService.saveTextAttachment(text);
        if (path) { await attachPaths([path]); return; }
      } catch (error) {
        handleErrorSilent(error, "save long chat paste");
      }
    }
    insertText(text);
  }, [attachPaths, chatId, insertText]);

  const handlePaste = useCallback((event: ClipboardEvent<HTMLTextAreaElement>) => {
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
      if (await attachClipboardFiles() > 0) return;
      if (text) { await pasteText(text); return; }
      // 网页剪贴板里既没图也没字：WebKit 有时不把系统位图交给网页，问后端读一次。
      await attachClipboardImage();
    })();
  }, [pushFileAttachment, attachClipboardFiles, attachClipboardImage, pasteText]);

  /** 两个不走网页 paste 事件的粘贴键；返回是否已处理。
   * - macOS 的 ⌃V：终端里用它贴图是习惯（Claude Code 同款），按「文件 → 位图 → 文字」读系统剪贴板；
   * - ⌘⇧V / Ctrl+Shift+V：文字原样内联，不转文件。 */
  const handlePasteKey = useCallback((event: KeyboardEvent): boolean => {
    if (!isTauriRuntime() || event.key.toLowerCase() !== "v") return false;
    if (event.shiftKey && isAppModKey(event)) {
      event.preventDefault();
      void readClipboardText(null).then((text) => { if (text) insertText(text); });
      return true;
    }
    if (detectAppPlatform() !== "macos" || !event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return false;
    event.preventDefault();
    void (async () => {
      if (await attachClipboardFiles() > 0) return;
      if (await attachClipboardImage()) return;
      const text = await readClipboardText(null);
      if (text) await pasteText(text);
    })();
    return true;
  }, [attachClipboardFiles, attachClipboardImage, insertText, pasteText]);

  return { handlePaste, handlePasteKey };
}
