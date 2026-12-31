// 回复里的内嵌预览块：预览 / 代码切换、复制源码、放大。
import "@/i18n/chatVisualResources";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Check, Code2, Copy, Eye, Maximize2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { handleErrorSilent } from "@/utils";
import ChatVisualFrame from "./ChatVisualFrame";
import { hasVisibleContent, sanitizeVisual, type SanitizedVisual } from "./chatVisualDocument";
import { CHAT_VISUAL_MAX_BYTES } from "./chatVisualSource";
import { useVisualFrameSlot } from "./useVisualFrameSlot";

export const CHAT_VISUAL_DEFAULT_HEIGHT = 240;
export const CHAT_VISUAL_MIN_HEIGHT = 40;
export const CHAT_VISUAL_MAX_HEIGHT = 520;

// 切标签 / 滚动窗口会重挂消息，记住量过的高度，免得重挂时整列跳动。
const HEIGHT_CACHE_LIMIT = 50;
const heightCache = new Map<string, number>();
function rememberHeight(code: string, height: number) {
  heightCache.delete(code);
  heightCache.set(code, height);
  if (heightCache.size > HEIGHT_CACHE_LIMIT) heightCache.delete(heightCache.keys().next().value!);
}

type Prepared =
  | { visual: SanitizedVisual; error?: undefined }
  | { visual?: undefined; error: "tooLarge" | "empty" | "unsafe" };

function prepare(code: string): Prepared {
  // UTF-8 字节数不小于字符数，先挡掉明显超限的，省一次编码。
  if (code.length > CHAT_VISUAL_MAX_BYTES || new TextEncoder().encode(code).byteLength > CHAT_VISUAL_MAX_BYTES) {
    return { error: "tooLarge" };
  }
  const visual = sanitizeVisual(code);
  if (!visual) return { error: "unsafe" };
  return hasVisibleContent(visual) ? { visual } : { error: "empty" };
}

interface ChatVisualBlockProps {
  code: string;
  /** 专用围栏直接预览；普通 html / svg 代码先显示代码。 */
  autoPreview: boolean;
  /** 原样的（已高亮）代码块。 */
  children: ReactNode;
}

export default function ChatVisualBlock({ code, autoPreview, children }: ChatVisualBlockProps) {
  const { t } = useTranslation("chatVisual");
  const containerRef = useRef<HTMLDivElement>(null);
  const [preview, setPreview] = useState(autoPreview);
  const [expanded, setExpanded] = useState(false);
  const [failed, setFailed] = useState(false);
  const [copied, setCopied] = useState(false);
  const [height, setHeight] = useState(() => heightCache.get(code) ?? CHAT_VISUAL_DEFAULT_HEIGHT);
  const wanted = preview || expanded;
  const prepared = useMemo(() => (wanted ? prepare(code) : null), [code, wanted]);
  const visual = prepared?.visual;
  const error = prepared?.error ?? (failed ? "failed" : undefined);
  const { live, show } = useVisualFrameSlot(containerRef, preview && !error);

  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 1200);
    return () => clearTimeout(timer);
  }, [copied]);

  // 对话停在底部时，预览量出真实高度后继续贴底，不把结尾挤出视野。
  const pinnedScroller = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const scroller = pinnedScroller.current;
    pinnedScroller.current = null;
    if (scroller) scroller.scrollTop = scroller.scrollHeight;
  }, [height]);

  const handleHeight = useCallback((next: number) => {
    // 所在标签被隐藏时量到 0，保留原高度。
    if (next <= 0) return;
    const scroller = containerRef.current?.closest<HTMLElement>(".agent-chat-scroll");
    if (scroller && scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 48) {
      pinnedScroller.current = scroller;
    }
    const clamped = Math.min(CHAT_VISUAL_MAX_HEIGHT, Math.max(CHAT_VISUAL_MIN_HEIGHT, next));
    rememberHeight(code, clamped);
    setHeight(clamped);
  }, [code]);
  const handleFail = useCallback(() => {
    setFailed(true);
    setExpanded(false);
  }, []);

  const notes = visual && [
    visual.removedScripts ? t("noScripts") : null,
    visual.removedRemote ? t("noRemote") : null,
  ].filter(Boolean).join(" ");

  return (
    <div
      ref={containerRef}
      data-testid="chat-visual"
      // 查找按源码计数：专用围栏整块不搜；普通 html / svg 只搜下面的代码。
      data-chat-find-skip={autoPreview || undefined}
      className="my-4 min-w-0 overflow-hidden rounded-xl border border-[var(--app-border)]"
    >
      <div data-chat-find-skip className="flex h-8 items-center gap-0.5 border-b border-[var(--app-border)] pl-3 pr-1.5 text-xs text-[var(--app-text-secondary)]">
        <span className="min-w-0 flex-1 truncate">{preview ? t("preview") : t("code")}</span>
        <IconTooltipButton
          label={preview ? t("showCode") : t("showPreview")}
          onClick={() => {
            setFailed(false);
            setPreview(!preview);
          }}
        >
          {preview ? <Code2 className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
        </IconTooltipButton>
        <IconTooltipButton
          label={t("copy")}
          onClick={() => {
            void navigator.clipboard.writeText(code)
              .then(() => setCopied(true))
              .catch((cause) => handleErrorSilent(cause, "copy chat visual source"));
          }}
        >
          {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
        </IconTooltipButton>
        {!error ? (
          <IconTooltipButton label={t("expand")} onClick={() => setExpanded(true)}>
            <Maximize2 className="h-3.5 w-3.5" />
          </IconTooltipButton>
        ) : null}
      </div>

      {preview && !error && visual ? (
        <>
          {live ? (
            <ChatVisualFrame
              visual={visual}
              title={t("preview")}
              height={height}
              onHeight={handleHeight}
              onFail={handleFail}
              className="block w-full border-0 bg-[var(--app-content)]"
            />
          ) : (
            <button
              type="button"
              style={{ height }}
              data-chat-find-skip
              className="flex w-full items-center justify-center text-xs text-[var(--app-text-tertiary)] hover:text-[var(--app-text-primary)]"
              onClick={show}
            >
              {t("load")}
            </button>
          )}
          {notes ? (
            <div data-chat-find-skip className="border-t border-[var(--app-border)] px-3 py-1 text-[length:var(--text-micro)] text-[var(--app-text-tertiary)]">
              {notes}
            </div>
          ) : null}
        </>
      ) : null}

      {error ? (
        <div role="alert" data-chat-find-skip className="flex items-center gap-2 px-3 py-1.5 text-xs text-[var(--app-status-danger)]">
          <span className="min-w-0 flex-1">{t(`error.${error}`)}</span>
          {error === "failed" ? (
            <button type="button" className="shrink-0 underline" onClick={() => setFailed(false)}>
              {t("retry")}
            </button>
          ) : null}
        </div>
      ) : null}
      {/* 预览时代码只藏不拆：查找数得到它，DOM 里也要有，匹配的序号才对得上。 */}
      {!autoPreview || !preview || error ? (
        <div hidden={preview && !error} className="[&>pre]:!m-0 [&>pre]:!rounded-none [&>pre]:!border-0">{children}</div>
      ) : null}

      {expanded && visual ? (
        <Dialog open onOpenChange={setExpanded}>
          <DialogContent className="flex h-[85vh] flex-col gap-3 p-4 sm:max-w-[min(1200px,92vw)]">
            <DialogTitle className="text-sm">{t("preview")}</DialogTitle>
            <DialogDescription className="sr-only">{t("expandHint")}</DialogDescription>
            <ChatVisualFrame
              visual={visual}
              title={t("expandedPreview")}
              onFail={handleFail}
              className="min-h-0 w-full flex-1 rounded-lg border border-[var(--app-border)] bg-[var(--app-content)]"
            />
          </DialogContent>
        </Dialog>
      ) : null}
    </div>
  );
}
