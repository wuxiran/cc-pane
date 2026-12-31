// 对话内查找条：⌘F / Ctrl+F 打开，Enter / Shift+Enter 前后跳，Esc 关闭。
import "@/i18n/chatFindStashResources";
import { useCallback, useEffect, useRef, useState } from "react";
import { ChevronDown, ChevronUp, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { isImeKeyEvent } from "@/utils/imeKey";
import { useChatFind, type ChatFindOptions } from "./useChatFind";
import { isAppModKey } from "./chatShortcutKeys";
import "./chatFind.css";

interface BarProps extends ChatFindOptions {
  query: string;
  onQuery: (query: string) => void;
  focusSeq: number;
  onClose: () => void;
}

function ChatFindBar({ query, onQuery, focusSeq, onClose, ...options }: BarProps) {
  const { t } = useTranslation("chatFindStash");
  const { total, position, searching, move } = useChatFind(query, options);
  const inputRef = useRef<HTMLInputElement | null>(null);
  useEffect(() => { inputRef.current?.focus(); inputRef.current?.select(); }, [focusSeq]);
  const status = !query.trim() || searching ? "" : total === 0 ? t("findNone") : t("findCount", { current: position + 1, total });

  return (
    <div
      role="search"
      aria-label={t("find")}
      className="absolute right-3 top-2 z-20 flex w-80 max-w-[calc(100%-1.5rem)] items-center gap-0.5 rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] py-1 pl-2.5 pr-1 text-xs shadow-lg"
      onKeyDown={(event) => {
        if (isImeKeyEvent(event)) return;
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          onClose();
        } else if (event.key === "Enter" && event.target === inputRef.current) {
          event.preventDefault();
          move(event.shiftKey ? -1 : 1);
        }
      }}
    >
      <input
        ref={inputRef}
        value={query}
        aria-label={t("find")}
        placeholder={t("findPlaceholder")}
        spellCheck={false}
        className="min-w-0 flex-1 bg-transparent text-[var(--app-text-primary)] outline-none placeholder:text-[var(--app-text-tertiary)]"
        onChange={(event) => onQuery(event.target.value)}
      />
      <span role="status" className="shrink-0 px-1 tabular-nums text-[var(--app-text-tertiary)]">{status}</span>
      <IconTooltipButton label={t("findPrevious")} kbd="Shift+Enter" side="bottom" disabled={total === 0} onClick={() => move(-1)}>
        <ChevronUp className="h-3.5 w-3.5" />
      </IconTooltipButton>
      <IconTooltipButton label={t("findNext")} kbd="Enter" side="bottom" disabled={total === 0} onClick={() => move(1)}>
        <ChevronDown className="h-3.5 w-3.5" />
      </IconTooltipButton>
      <IconTooltipButton label={t("findClose")} kbd="Esc" side="bottom" onClick={onClose}>
        <X className="h-3.5 w-3.5" />
      </IconTooltipButton>
    </div>
  );
}

export default function ChatFind(options: ChatFindOptions) {
  const { scrollRef } = options;
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [focusSeq, setFocusSeq] = useState(0);
  const openRef = useRef(open);
  openRef.current = open;
  const returnFocus = useRef<HTMLElement | null>(null);

  const close = useCallback(() => {
    setOpen(false);
    if (returnFocus.current?.isConnected) returnFocus.current.focus({ preventScroll: true });
    returnFocus.current = null;
  }, []);

  useEffect(() => {
    const surface = () => scrollRef.current?.closest(".agent-chat-shell") ?? null;
    // 点消息正文不会让任何元素获得焦点（activeElement 是 body），用最后一次按下的位置判断焦点归谁。
    let pointerInside = false;
    const onPointerDown = (event: PointerEvent) => {
      pointerInside = Boolean(event.target instanceof Node && surface()?.contains(event.target));
    };
    const ownsKey = (event: KeyboardEvent) => {
      const shell = surface();
      if (!shell || !(event.target instanceof Node)) return false;
      if (shell.contains(event.target)) return true;
      return event.target === document.body && pointerInside && (shell.checkVisibility?.() ?? true);
    };
    // 冒泡阶段：用户把 Ctrl+F 绑给别的动作时，全局快捷键在捕获阶段先处理并拦下。
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || isImeKeyEvent(event)) return;
      if (event.key === "Escape" && openRef.current && event.target === document.body && ownsKey(event)) {
        event.preventDefault();
        close();
        return;
      }
      if (event.key.toLowerCase() !== "f" || event.shiftKey || !isAppModKey(event) || !ownsKey(event)) return;
      event.preventDefault();
      if (!openRef.current) returnFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      setOpen(true);
      setFocusSeq((previous) => previous + 1);
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [scrollRef, close]);

  return open ? <ChatFindBar {...options} query={query} onQuery={setQuery} focusSeq={focusSeq} onClose={close} /> : null;
}
