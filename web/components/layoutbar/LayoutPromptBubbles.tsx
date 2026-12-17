// 布局条气泡层：没在看的布局下方浮一个气泡，写着你在那边最后说的话，
// 颜色表示状态（蓝=在干活、琥珀=等你）。做完 / 出错没看的放在通知面板的「任务完成」里，不在这里浮着。
// 只在分屏终端界面显示：首页 / 工作台下布局条下方就是画布，浮层会盖住内容。
// 点 × 收起（标签里本来就有状态图标，不再另留圆点），悬停布局标签再展开；状态或输入一变就重新弹出。
// 走 portal + fixed 定位：布局条本身 overflow-hidden，气泡放里面会被裁掉。
import { useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useActivityBarStore, useTerminalStatusStore } from "@/stores";
import { useSessionPromptStore } from "@/stores/useSessionPromptStore";
import { useNotificationStore } from "@/stores/useNotificationStore";
import { waitingDetail } from "@/lib/notificationText";
import type { PaneNode } from "@/types";
import { pickLayoutBubble, type BubbleTone, type LayoutBubble } from "./layoutPromptBubble";
import { fetchSessionPrompt, useSessionPromptBridge } from "./useSessionPromptBridge";

/** 布局条只提醒还在进行的事。 */
const BUBBLE_TONES: ReadonlySet<BubbleTone> = new Set(["waiting", "running"]);

/** 每个会话只补读一次转录（之后靠新一轮开始时的刷新）。 */
const requested = new Set<string>();

const TONE_COLOR: Record<BubbleTone, string> = {
  running: "var(--app-accent)",
  waiting: "var(--app-status-warning)",
  done: "var(--app-status-success)",
  failed: "var(--app-status-danger)",
};

const TONE_LABEL_KEY = {
  running: "promptBubbleRunning",
  waiting: "promptBubbleWaiting",
  done: "promptBubbleDone",
  failed: "promptBubbleFailed",
} as const satisfies Record<BubbleTone, string>;

interface TabRect {
  left: number;
  bottom: number;
  width: number;
}

function tabSelector(layoutId: string): string {
  const id = typeof CSS !== "undefined" && CSS.escape ? CSS.escape(layoutId) : layoutId;
  return `[role="tab"][data-layout-id="${id}"]`;
}

/** 量布局标签的位置；滚出布局条可视区的不给位置（气泡跟着隐藏）。 */
function measureTabs(layoutIds: readonly string[]): Record<string, TabRect> {
  const rects: Record<string, TabRect> = {};
  for (const layoutId of layoutIds) {
    const el = document.querySelector<HTMLElement>(tabSelector(layoutId));
    if (!el) continue;
    const rect = el.getBoundingClientRect();
    const viewport = el.closest("[data-layout-scroll-viewport]")?.getBoundingClientRect();
    if (viewport && (rect.right < viewport.left + 8 || rect.left > viewport.right - 8)) continue;
    rects[layoutId] = { left: Math.round(rect.left), bottom: Math.round(rect.bottom), width: Math.round(rect.width) };
  }
  return rects;
}

function sameRects(a: Record<string, TabRect>, b: Record<string, TabRect>): boolean {
  const keys = Object.keys(a);
  if (keys.length !== Object.keys(b).length) return false;
  return keys.every((k) => b[k] && a[k].left === b[k].left && a[k].bottom === b[k].bottom && a[k].width === b[k].width);
}

function useTabRects(layoutIds: readonly string[]): Record<string, TabRect> {
  const [rects, setRects] = useState<Record<string, TabRect>>({});
  const key = layoutIds.join("|");
  useEffect(() => {
    const ids = key ? key.split("|") : [];
    let frame = 0;
    const update = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const next = measureTabs(ids);
        setRects((prev) => (sameRects(prev, next) ? prev : next));
      });
    };
    update();
    // 拖动排序、布局条内滚动都会挪位置；低频兜底比逐帧测量省
    const interval = setInterval(update, 400);
    window.addEventListener("resize", update);
    document.addEventListener("scroll", update, true);
    return () => {
      cancelAnimationFrame(frame);
      clearInterval(interval);
      window.removeEventListener("resize", update);
      document.removeEventListener("scroll", update, true);
    };
  }, [key]);
  return rects;
}

/** 鼠标正停在哪个布局标签上（悬停展开已点掉的气泡）。 */
function useHoveredLayoutTab(): string | null {
  const [hovered, setHovered] = useState<string | null>(null);
  useEffect(() => {
    const over = (event: PointerEvent) => {
      const target = event.target instanceof Element ? event.target : null;
      const tab = target?.closest<HTMLElement>('[role="tab"][data-layout-id]');
      setHovered(tab?.dataset.layoutId ?? null);
    };
    document.addEventListener("pointerover", over);
    return () => document.removeEventListener("pointerover", over);
  }, []);
  return hovered;
}

function Bubble({
  bubble,
  waitingFor,
  rect,
  dismissed,
  tabHovered,
  onOpen,
  onDismiss,
}: {
  bubble: LayoutBubble;
  /** 在等你什么（屏幕上的原话）；拿不到为 null。 */
  waitingFor: string | null;
  rect: TabRect;
  dismissed: boolean;
  tabHovered: boolean;
  onOpen: () => void;
  onDismiss: () => void;
}) {
  const { t } = useTranslation("panes");
  const [selfHovered, setSelfHovered] = useState(false);
  const color = TONE_COLOR[bubble.tone];
  const status = t(TONE_LABEL_KEY[bubble.tone]);
  const expanded = selfHovered || tabHovered;
  const text = waitingFor ?? bubble.prompt ?? status;
  const others = bubble.others > 0 ? t("promptBubbleOthers", { count: bubble.others }) : null;
  // 正文已经是状态文案时，第二行不再重复一遍
  const footnote = [text === status ? null : status, others].filter(Boolean).join(" · ");
  const dot = (
    <span
      aria-hidden="true"
      className={`inline-block h-2 w-2 shrink-0 rounded-full ${bubble.tone === "running" ? "animate-pulse" : ""}`}
      style={{ background: color }}
    />
  );

  if (dismissed && !expanded) return null;

  return (
    <div
      data-testid="layout-prompt-bubble"
      data-tone={bubble.tone}
      className="pointer-events-auto fixed flex items-start gap-1.5 rounded-lg border px-2 py-1 text-[11px] leading-[1.35] shadow-md"
      style={{
        left: rect.left,
        top: rect.bottom + 3,
        width: Math.min(Math.max(rect.width, 180), 280),
        background: `color-mix(in srgb, ${color} 14%, var(--app-panel-bg))`,
        borderColor: `color-mix(in srgb, ${color} 45%, transparent)`,
        color: "var(--app-text-primary)",
      }}
      onPointerEnter={() => setSelfHovered(true)}
      onPointerLeave={() => setSelfHovered(false)}
    >
      <span className="mt-[3px]">{dot}</span>
      <button
        type="button"
        className="min-w-0 flex-1 text-left"
        title={text}
        onClick={onOpen}
      >
        <span className={expanded ? "line-clamp-3 break-words" : "block truncate"}>
          {text}
        </span>
        {expanded && footnote ? (
          <span className="mt-0.5 block text-[10px]" style={{ color }}>
            {footnote}
          </span>
        ) : null}
      </button>
      {!expanded && bubble.others > 0 ? (
        <span className="shrink-0 text-[10px]" style={{ color: "var(--app-text-tertiary)" }}>
          +{bubble.others}
        </span>
      ) : null}
      <button
        type="button"
        data-testid="layout-prompt-dismiss"
        aria-label={t("promptBubbleDismiss")}
        className="-mr-0.5 mt-px flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-sm hover:bg-[var(--app-hover)]"
        style={{ color: "var(--app-text-tertiary)" }}
        onClick={() => {
          setSelfHovered(false);
          onDismiss();
        }}
      >
        <X className="h-3 w-3" />
      </button>
    </div>
  );
}

export default function LayoutPromptBubbles({
  layouts,
  onOpen,
}: {
  /** 只传你没在看的布局（当前布局不显示气泡）。 */
  layouts: readonly { id: string; tree: PaneNode }[];
  onOpen: (layoutId: string, sessionId: string) => void;
}) {
  useSessionPromptBridge();
  const statusMap = useTerminalStatusStore((s) => s.statusMap);
  const prompts = useSessionPromptStore((s) => s.prompts);
  const unseen = useSessionPromptStore((s) => s.unseen);
  const dismissedMap = useSessionPromptStore((s) => s.dismissed);
  const dismiss = useSessionPromptStore((s) => s.dismiss);
  const notifications = useNotificationStore((s) => s.notifications);
  const hoveredLayoutId = useHoveredLayoutTab();
  const inPanes = useActivityBarStore((s) => s.appViewMode === "panes");

  const bubbles = useMemo(
    () =>
      layouts.flatMap((layout) => {
        const bubble = pickLayoutBubble(layout.tree, statusMap, prompts, unseen, BUBBLE_TONES);
        return bubble ? [{ layoutId: layout.id, bubble }] : [];
      }),
    [layouts, statusMap, prompts, unseen],
  );
  const rects = useTabRects(bubbles.map((b) => b.layoutId));

  // 冷启动 / 重启后还没有输入记录的会话，补读一次
  const missing = bubbles.filter((b) => !b.bubble.prompt).map((b) => b.bubble.sessionId).join("|");
  useEffect(() => {
    if (!missing) return;
    for (const sessionId of missing.split("|")) {
      if (!requested.has(sessionId)) {
        requested.add(sessionId);
        void fetchSessionPrompt(sessionId);
      }
    }
  }, [missing]);

  if (typeof document === "undefined" || !inPanes || bubbles.length === 0) return null;
  return createPortal(
    <div data-testid="layout-prompt-bubbles" className="pointer-events-none fixed inset-0 z-40">
      {bubbles.map(({ layoutId, bubble }) => {
        const rect = rects[layoutId];
        if (!rect) return null;
        return (
          <Bubble
            key={layoutId}
            bubble={bubble}
            waitingFor={bubble.tone === "waiting" ? waitingDetail(notifications, bubble.sessionId) : null}
            rect={rect}
            dismissed={dismissedMap[layoutId] === bubble.signature}
            tabHovered={hoveredLayoutId === layoutId}
            onOpen={() => onOpen(layoutId, bubble.sessionId)}
            onDismiss={() => dismiss(layoutId, bubble.signature)}
          />
        );
      })}
    </div>,
    document.body,
  );
}
