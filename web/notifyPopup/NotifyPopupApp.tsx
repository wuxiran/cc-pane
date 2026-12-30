// 通知卡片窗口（mode=notify-popup）根组件。
//
// 数据：卡片来自后端（挂载拉全量 + `notify-popup:cards` 推送）；会话标题 / 项目 / CLI
// 来自主窗口推来的会话目录（与侧栏、任务球同一套命名）。窗口尺寸跟随内容高度，由这里
// 量出后报给后端，后端负责贴角定位。窗口本身不抢焦点：用户点进回复框时才成为 key window。
import { useCallback, useEffect, useRef, useState } from "react";
import { BellOff } from "lucide-react";
import { useTranslation } from "react-i18next";
import { listenCCChan } from "@/ccchan/listen";
import type { SessionDirectoryEntry, SessionDirectoryPayload } from "@/ccchan/types";
import { SESSION_DIRECTORY_EVENT } from "@/ccchan/usePetSessions";
import { MuteDurationPicker } from "@/components/notifications/NotificationMuteControls";
import { TooltipProvider } from "@/components/ui/tooltip";
import { notificationPreferencesService } from "@/services/notificationPreferencesService";
import {
  NOTIFY_POPUP_CARDS_EVENT,
  notifyPopupService,
  type NotifyPopupCard as PopupCard,
} from "@/services/notifyPopupService";
import NotifyPopupCard from "./NotifyPopupCard";
import {
  dismissCard,
  dismissCards,
  goToLayoutCard,
  popOutCard,
  replyToCard,
  requestDirectory,
  viewCard,
} from "./notifyPopupActions";
import { cardTurnPrompt, RESPONDED_DISMISS_MS, splitVisibleCards } from "./notifyPopupModel";

function logFailure(action: string) {
  return (error: unknown) => console.warn(`[notify-popup] ${action} failed:`, error);
}

function useCards(): PopupCard[] {
  const [cards, setCards] = useState<PopupCard[]>([]);
  useEffect(() => {
    let disposed = false;
    // 推送比首拉更新：首拉还没回来时若已收到推送，丢弃首拉结果。
    let pushed = false;
    const stop = listenCCChan<PopupCard[]>(NOTIFY_POPUP_CARDS_EVENT, ({ payload }) => {
      if (!Array.isArray(payload)) return;
      pushed = true;
      setCards(payload);
    }, () => {
      void notifyPopupService.getCards()
        .then((list) => { if (!disposed && !pushed) setCards(list); })
        .catch(logFailure("load cards"));
    });
    return () => { disposed = true; stop(); };
  }, []);
  return cards;
}

function useSessionDirectory(): ReadonlyMap<string, SessionDirectoryEntry> {
  const [directory, setDirectory] = useState<ReadonlyMap<string, SessionDirectoryEntry>>(new Map());
  useEffect(() => listenCCChan<SessionDirectoryPayload>(SESSION_DIRECTORY_EVENT, ({ payload }) => {
    const sessions = Array.isArray(payload?.sessions) ? payload.sessions : [];
    setDirectory(new Map(sessions.map((entry) => [entry.sessionId, entry])));
  }, () => {
    void requestDirectory().catch(logFailure("request directory"));
  }), []);
  return directory;
}

/** 内容高度变化 → 报给后端改窗口尺寸。 */
function useReportHeight(ref: React.RefObject<HTMLDivElement | null>): void {
  useEffect(() => {
    const element = ref.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    let last = 0;
    const report = () => {
      const height = Math.ceil(element.getBoundingClientRect().height);
      if (height <= 0 || height === last) return;
      last = height;
      void notifyPopupService.resize(height).catch(logFailure("resize"));
    };
    const observer = new ResizeObserver(report);
    observer.observe(element);
    report();
    return () => observer.disconnect();
  }, [ref]);
}

/**
 * 每张卡的「你的输入」快照：只收属于这张卡那一轮的输入（见 cardTurnPrompt），一旦记下
 * 就不再变；还没等到时，后续目录更新里同一轮的输入（补读）仍可补上，之后某轮的永远不收。
 * 卡片消失即丢弃。
 */
function useCardPrompts(
  cards: readonly PopupCard[],
  directory: ReadonlyMap<string, SessionDirectoryEntry>,
): Readonly<Record<string, string>> {
  const [prompts, setPrompts] = useState<Record<string, string>>({});
  useEffect(() => {
    setPrompts((current) => {
      const next: Record<string, string> = {};
      let changed = false;
      for (const card of cards) {
        const kept = current[card.id];
        const prompt = kept ?? cardTurnPrompt(card, directory.get(card.sessionId));
        if (prompt) next[card.id] = prompt;
        if (prompt !== kept) changed = true;
      }
      if (Object.keys(current).length !== Object.keys(next).length) changed = true;
      return changed ? next : current;
    });
  }, [cards, directory]);
  return prompts;
}

/** 静音入口：选好时长后后端清空卡片并销毁本窗口，所以成功后不用再处理界面。 */
function PopupMuteBar() {
  const { t } = useTranslation("notifications");
  const [open, setOpen] = useState(false);
  return (
    <div className="self-end rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] px-3 py-1.5 text-[length:var(--text-small)] shadow-lg">
      <button
        type="button"
        aria-expanded={open}
        className="ml-auto flex items-center gap-1 text-[var(--app-text-secondary)] hover:text-[var(--app-text-primary)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
        onClick={() => setOpen((value) => !value)}
      >
        <BellOff aria-hidden="true" size={12} />
        {t("mute.title")}
      </button>
      {open && (
        <div className="mt-1.5">
          <MuteDurationPicker
            onMute={async (until) => {
              await notificationPreferencesService.setMute(until);
            }}
          />
        </div>
      )}
    </div>
  );
}

export default function NotifyPopupApp() {
  const { t } = useTranslation("notifications");
  const cards = useCards();
  const directory = useSessionDirectory();
  const cardPrompts = useCardPrompts(cards, directory);
  const [responded, setResponded] = useState<Record<string, number>>({});
  const containerRef = useRef<HTMLDivElement>(null);
  useReportHeight(containerRef);

  const reply = useCallback(async (card: PopupCard, text: string) => {
    await replyToCard(card, text);
    setResponded((current) => ({ ...current, [card.id]: Date.now() }));
    window.setTimeout(() => {
      void dismissCard(card).catch(logFailure("dismiss"));
    }, RESPONDED_DISMISS_MS);
  }, []);

  const { visible, hiddenCount } = splitVisibleCards(cards);

  return (
    <TooltipProvider>
      <div ref={containerRef} data-testid="notify-popup" className="flex flex-col gap-2 p-1.5">
        {visible.map((card) => (
          <NotifyPopupCard
            key={card.id}
            card={card}
            entry={directory.get(card.sessionId)}
            respondedAt={responded[card.id]}
            lastPrompt={cardPrompts[card.id]}
            onView={(target) => void viewCard(target).catch(logFailure("view"))}
            onPopOut={(target) => void popOutCard(target).catch(logFailure("pop out"))}
            onGoToLayout={(target) => void goToLayoutCard(target).catch(logFailure("go to layout"))}
            onDismiss={(target) => void dismissCard(target).catch(logFailure("dismiss"))}
            onReply={reply}
          />
        ))}
        {hiddenCount > 0 && (
          <div className="flex items-center rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] px-3 py-1.5 text-[length:var(--text-small)] text-[var(--app-text-secondary)] shadow-lg">
            <span>{t("notifyPopup.more", { count: hiddenCount })}</span>
            <span className="flex-1" />
            <button
              type="button"
              className="text-[var(--app-accent)] hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
              onClick={() => void dismissCards(cards).catch(logFailure("dismiss all"))}
            >
              {t("notifyPopup.dismissAll")}
            </button>
          </div>
        )}
        {visible.length > 0 && <PopupMuteBar />}
      </div>
    </TooltipProvider>
  );
}
