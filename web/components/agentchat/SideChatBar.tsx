// 侧边对话顶部：来自哪个对话，以及把最新回答引用回去。
import "@/i18n/sideChatResources";
import { useState } from "react";
import { CornerUpLeft, Quote } from "lucide-react";
import { useTranslation } from "react-i18next";
import { focusTab } from "@/hooks/useFocusTab";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useSideChatStore, type SideChatLink } from "@/stores/useSideChatStore";
import { asTabId } from "@/types/ids";
import { handleErrorSilent } from "@/utils/errorHandler";
import { appendQuoteToDraft } from "./chatCite";
import { lastAssistantReply } from "./codexHandoffPrompt";

const BUTTON = "flex shrink-0 items-center gap-1 rounded-md px-1.5 py-0.5 text-[var(--app-text-secondary)] transition-colors hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)] disabled:pointer-events-none disabled:opacity-40";

function goToMain(parentId: string): void {
  if (focusTab(asTabId(parentId), { focusContent: true })) return;
  void Promise.all([import("@/stores/useDockChatStore"), import("@/stores/useRightDockStore")])
    .then(([{ useDockChatStore }, { useRightDockStore }]) => {
      if (!useDockChatStore.getState().chats.some((chat) => chat.id === parentId)) return;
      useDockChatStore.getState().select(parentId);
      useRightDockStore.setState({ visible: true, activeView: "chat" });
    })
    .catch((error) => handleErrorSilent(error, "show main chat"));
}

function Bar({ chatId, link }: { chatId: string; link: SideChatLink }) {
  const { t } = useTranslation("sideChat");
  const parentOpen = useAgentChatStore((state) => Boolean(state.chats[link.parentId]));
  const busy = useAgentChatStore((state) => {
    const chat = state.chats[chatId];
    return chat?.snapshot?.phase === "generating" || Boolean(chat?.pendingPrompt);
  });
  const reply = useAgentChatStore((state) => {
    const latest = lastAssistantReply(state.chats[chatId]?.items ?? []);
    return latest === link.inheritedReply ? "" : latest;
  });
  const [added, setAdded] = useState("");
  const done = Boolean(reply) && added === reply;
  return (
    <div data-testid="side-chat-bar" className="flex shrink-0 items-center gap-2 border-b border-[var(--app-border)] px-3 py-1 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
      <span className="shrink-0">{t("title")}</span>
      <button type="button" title={t("goToMain")} disabled={!parentOpen} className={`${BUTTON} min-w-0 shrink`} onClick={() => goToMain(link.parentId)}>
        <CornerUpLeft className="h-3 w-3 shrink-0" aria-hidden="true" />
        <span className="truncate">{parentOpen ? t("origin", { title: link.parentTitle }) : t("originClosed")}</span>
      </button>
      <span className="flex-1" />
      <button
        type="button"
        title={reply && !busy ? t("addHint") : t("addNoAnswer")}
        disabled={!parentOpen || busy || !reply || done}
        className={BUTTON}
        onClick={() => { if (appendQuoteToDraft(link.parentId, reply)) setAdded(reply); }}
      >
        <Quote className="h-3 w-3" aria-hidden="true" />
        {t(done ? "added" : "addToMain")}
      </button>
    </div>
  );
}

export default function SideChatBar({ chatId }: { chatId: string }) {
  const link = useSideChatStore((state) => state.links[chatId]);
  return link ? <Bar chatId={chatId} link={link} /> : null;
}
