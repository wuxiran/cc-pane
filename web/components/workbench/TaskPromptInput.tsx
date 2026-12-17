import { useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { FileText, ImageIcon, SendHorizontal, X } from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { formatTerminalPathsForShell } from "@/components/panes/terminalDropPaths";
import { insertAtCursor, useAttachmentDropPaste } from "./useAttachmentDropPaste";

const IMAGE_EXT = /\.(png|jpe?g|gif|webp|bmp|heic|tiff?)$/i;

function baseName(path: string): string {
  const parts = path.split(/[\\/]+/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

/** 发出去的文本：正文在前，附件路径另起一行，按 shell 规则加引号（与新建任务的「第一句话」一致）。 */
export function composePrompt(text: string, attachments: readonly string[]): string {
  const files = formatTerminalPathsForShell([...attachments], { runtimeKind: "local" });
  return [text.trim(), files].filter((part) => part.length > 0).join("\n");
}

interface TaskPromptInputProps {
  /** 拖放命中区域：文字 / 文件丢到这里都算进输入框（默认是输入框自己）。 */
  dropHostRef?: RefObject<HTMLElement | null>;
  /** 焦点在拖放区域里任何地方时的粘贴也收进来（详情面板用）。 */
  pasteAnywhere?: boolean;
  onSend: (text: string) => Promise<boolean> | boolean | void;
}

/**
 * 任务详情面板底部的输入框：直接打字发给任务的会话。
 * 文字可以拖进来；文件 / 图片拖进来或从剪贴板粘贴（截图、Finder 复制的文件）变成附件，发送时附上路径。
 */
export function TaskPromptInput({ dropHostRef, pasteAnywhere = false, onSend }: TaskPromptInputProps) {
  const { t } = useTranslation("workbench");
  const [text, setText] = useState("");
  const [attachments, setAttachments] = useState<string[]>([]);
  const [sending, setSending] = useState(false);
  const boxRef = useRef<HTMLDivElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  const addAttachments = (paths: readonly string[]) => {
    const clean = paths.filter((path) => path.length > 0);
    if (clean.length === 0) return;
    setAttachments((current) => [...current, ...clean.filter((path) => !current.includes(path))]);
  };

  const { dragActive, onPaste } = useAttachmentDropPaste({
    hostRef: dropHostRef ?? boxRef,
    pasteAnywhere,
    inputRef: textareaRef,
    onPaths: addAttachments,
    insertText: (value) => insertAtCursor(textareaRef.current, setText, value),
  });

  const send = async () => {
    const prompt = composePrompt(text, attachments);
    if (!prompt || sending) return;
    setSending(true);
    try {
      const result = await onSend(prompt);
      if (result !== false) {
        setText("");
        setAttachments([]);
      }
    } finally {
      setSending(false);
    }
  };

  const onKeyDown = (event: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key !== "Enter" || event.shiftKey) return;
    // 输入法选词时的回车不是发送。
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    event.preventDefault();
    void send();
  };

  const canSend = (text.trim().length > 0 || attachments.length > 0) && !sending;

  return (
    <div
      ref={boxRef}
      data-testid="task-prompt-input"
      data-drop-active={dragActive || undefined}
      className="flex shrink-0 flex-col gap-1 border-t border-[var(--app-border)] px-3 pt-2 data-[drop-active]:bg-[var(--app-hover)]"
    >
      {attachments.length > 0 && (
        <ul className="flex flex-wrap gap-1" aria-label={t("detail.input.attachments")}>
          {attachments.map((path) => (
            <li
              key={path}
              title={path}
              className="flex max-w-[160px] items-center gap-1 rounded border border-[var(--app-border)] px-1.5 py-0.5 text-[length:var(--text-caption)] text-[var(--app-text-secondary)]"
            >
              {IMAGE_EXT.test(path) ? <ImageIcon className="size-3 shrink-0" /> : <FileText className="size-3 shrink-0" />}
              <span className="truncate">{baseName(path)}</span>
              <button
                type="button"
                aria-label={t("detail.input.removeAttachment", { name: baseName(path) })}
                className="shrink-0 text-[var(--app-text-tertiary)] hover:text-[var(--app-text-primary)]"
                onClick={() => setAttachments((current) => current.filter((item) => item !== path))}
              >
                <X className="size-3" />
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="flex items-end gap-1.5">
        <textarea
          ref={textareaRef}
          rows={2}
          value={text}
          aria-label={t("detail.input.label")}
          placeholder={t("detail.input.placeholder")}
          onChange={(event) => setText(event.target.value)}
          onKeyDown={onKeyDown}
          onPaste={onPaste}
          className="min-h-[44px] flex-1 resize-none rounded border border-[var(--app-border)] bg-[var(--app-panel-bg)] px-2 py-1 text-[length:var(--text-small)] text-[var(--app-text-primary)] outline-none focus:border-[var(--app-accent)]"
        />
        <IconTooltipButton label={t("detail.input.send")} disabled={!canSend} onClick={() => void send()}>
          <SendHorizontal className="size-3.5" />
        </IconTooltipButton>
      </div>
    </div>
  );
}
