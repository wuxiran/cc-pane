import { useEffect } from "react";
import { emitTo } from "@tauri-apps/api/event";
import { focusNotificationSession } from "@/components/notifications/notificationActions";
import { collectPanels } from "@/lib/paneTree";
import { clampNotificationPrompt } from "@/lib/notificationPrompt";
import { useSessionPromptStore } from "@/stores/useSessionPromptStore";
import { navigateToSettings } from "@/components/settings/settingsNavigation";
import { openBotChat, requestBotCreate } from "@/components/bots/openBotChat";
import { botService } from "@/services/botService";
import { invokeIfTauri } from "@/services/runtime";
import { useCCChanStore } from "@/stores/useCCChanStore";
import { useActivityBarStore, usePanesStore, useSettingsStore } from "@/stores";
import { useTabViewStateStore } from "@/stores/useTabViewStateStore";
import { useTerminalInputActivityStore } from "@/stores/useTerminalInputActivityStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { useResumeBindingStore } from "@/stores/useResumeBindingStore";
import { useWorkspacesStore } from "@/stores/useWorkspacesStore";
import { sessionIndexService } from "@/services/sessionIndexService";
import { toLabels } from "@/hooks/useFirstPromptIndex";
import { resolveSessionNaming, sessionResumeIds } from "@/hooks/ccchanSessionNaming";
import type { SessionLabelIndex } from "@/components/sidebar/workspaceTerminals";
import { listenCCChan } from "@/ccchan/listen";
import { REQUEST_DIRECTORY_EVENT, SESSION_DIRECTORY_EVENT } from "@/ccchan/usePetSessions";
import type { CCChanSettings, SessionDirectoryEntry } from "@/ccchan/types";
import {
  NOTIFY_POPUP_CLOSED_EVENT,
  NOTIFY_POPUP_LABEL,
  NOTIFY_POPUP_REQUEST_DIRECTORY_EVENT,
} from "@/services/notifyPopupService";

const DIRECTORY_THROTTLE_MS = 300;
/** 会话索引标签的重查间隔（只读 SQLite；索引本身由侧栏的 useFirstPromptIndex 增量刷新）。 */
const LABEL_REFRESH_MS = 60_000;

async function showMain() {
  await invokeIfTauri("focus_ccchan_main");
}

/**
 * 会话目录：会话 id → 标题 + 项目/CLI 上下文 + 用户此刻是否在看（主窗口聚焦且标签可见）
 * + 最后一次真实键盘输入（任务球「最近输入优先」）+ 是否主窗口当前激活的会话。
 * 任务球是独立 webview，读不到主窗口 store，这些只能经这条通道过去。
 *
 * 标题与侧栏会话卡同一规则（见 ccchanSessionNaming）；没有标签的会话也列出，
 * 经 resume 绑定查会话索引命名，id 前缀只作最后兜底。
 */
export function buildSessionDirectory(focused: boolean, labels?: SessionLabelIndex): SessionDirectoryEntry[] {
  const panes = usePanesStore.getState();
  const views = useTabViewStateStore.getState();
  const inputs = useTerminalInputActivityStore.getState().entries;
  const bindings = useResumeBindingStore.getState().bindings;
  const workspaces = useWorkspacesStore.getState().workspaces;
  const activePanel = panes.activePane();
  const promptState = useSessionPromptStore.getState();
  const entries: SessionDirectoryEntry[] = [];
  for (const sessionId of useTerminalStatusStore.getState().statusMap.keys()) {
    const location = panes.findTabBySessionAcrossLayouts(sessionId);
    const tab = location?.tab ?? null;
    const naming = resolveSessionNaming({
      sessionId,
      tab,
      boundResumeId: bindings[sessionId]?.resumeId,
      labels,
      workspaces,
    });
    // 与 locateNotificationSession 同口径的 1 起窗格序号（复用本次反查结果，不再查第二遍）。
    const paneIndex = location
      ? Math.max(collectPanels(location.tree).findIndex((panel) => panel.id === location.panel.id), 0) + 1
      : null;
    entries.push({
      sessionId,
      title: naming.title,
      projectName: naming.projectName,
      cli: naming.cli,
      viewed: focused && Boolean(tab && views.getAggregate(tab.id)?.anyVisible),
      lastInputAt: inputs[sessionId]?.lastInputAt ?? null,
      active: Boolean(location && tab && activePanel?.id === location.panel.id && activePanel.activeTabId === tab.id),
      inLayout: Boolean(tab),
      layoutName: location?.layoutName ?? null,
      paneIndex,
      lastPrompt: clampNotificationPrompt(promptState.prompts[sessionId]) ?? null,
      lastPromptAt: promptState.promptAt[sessionId] ?? null,
      turnStartedAt: promptState.turnStartedAt[sessionId] ?? null,
    });
  }
  return entries;
}

/** 目录里全部会话的 resume id（会话索引精确查询的键）。 */
export function collectDirectoryResumeIds(): string[] {
  const panes = usePanesStore.getState();
  const bindings = useResumeBindingStore.getState().bindings;
  const ids = new Set<string>();
  for (const sessionId of useTerminalStatusStore.getState().statusMap.keys()) {
    const tab = panes.findTabBySessionAcrossLayouts(sessionId)?.tab ?? null;
    sessionResumeIds({ sessionId, tab, boundResumeId: bindings[sessionId]?.resumeId })
      .forEach((id) => ids.add(id));
  }
  return [...ids].sort();
}

/**
 * 主窗口 → 宠物窗口 / 通知卡片窗口推会话目录（只推给存活的那几个，节流）。
 * 卡片窗口按需创建、无卡即销毁：它挂载时发 request（视为存活），后端销毁时广播 closed。
 */
function startDirectoryPublisher(): () => void {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;
  let notifyPopupAlive = false;
  let labels: SessionLabelIndex = new Map();
  let labelKey: string | null = null;
  let labelAt = 0;
  let labelInFlight = false;

  // 会话索引标签：resume id 集合变化或超过 LABEL_REFRESH_MS 才重查，查完再推一次。
  const ensureLabels = () => {
    if (labelInFlight) return;
    const ids = collectDirectoryResumeIds();
    const key = ids.join("\n");
    if (key === labelKey && Date.now() - labelAt < LABEL_REFRESH_MS) return;
    labelKey = key;
    labelAt = Date.now();
    if (ids.length === 0) {
      labels = new Map();
      return;
    }
    labelInFlight = true;
    void sessionIndexService.lookup(ids)
      .then((found) => {
        if (disposed) return;
        labels = toLabels(found);
        schedule();
      })
      .catch(() => {})
      .finally(() => { labelInFlight = false; });
  };
  const publish = () => {
    timer = null;
    const toPet = useCCChanStore.getState().settings.windowVisible;
    if (!toPet && !notifyPopupAlive) return;
    ensureLabels();
    const focused = typeof document === "undefined" || document.hasFocus();
    const payload = { sessions: buildSessionDirectory(focused, labels) };
    if (toPet) void emitTo("ccchan", SESSION_DIRECTORY_EVENT, payload).catch(() => {});
    if (notifyPopupAlive) void emitTo(NOTIFY_POPUP_LABEL, SESSION_DIRECTORY_EVENT, payload).catch(() => {});
  };
  const schedule = () => {
    if (!timer) timer = setTimeout(publish, DIRECTORY_THROTTLE_MS);
  };
  const onHistoryUpdated = () => {
    labelAt = 0;
    schedule();
  };
  const unsubscribers = [
    useTerminalStatusStore.subscribe(schedule),
    usePanesStore.subscribe(schedule),
    useTabViewStateStore.subscribe(schedule),
    useCCChanStore.subscribe(schedule),
    useTerminalInputActivityStore.subscribe(schedule),
    useResumeBindingStore.subscribe(schedule),
    useWorkspacesStore.subscribe(schedule),
    useSessionPromptStore.subscribe(schedule),
  ];
  window.addEventListener("focus", schedule);
  window.addEventListener("blur", schedule);
  window.addEventListener("cc-panes:history-updated", onHistoryUpdated);
  const stopRequest = listenCCChan(REQUEST_DIRECTORY_EVENT, schedule);
  const stopPopupRequest = listenCCChan(NOTIFY_POPUP_REQUEST_DIRECTORY_EVENT, () => {
    notifyPopupAlive = true;
    schedule();
  });
  const stopPopupClosed = listenCCChan(NOTIFY_POPUP_CLOSED_EVENT, () => {
    notifyPopupAlive = false;
  });
  return () => {
    disposed = true;
    if (timer) clearTimeout(timer);
    unsubscribers.forEach((fn) => fn());
    window.removeEventListener("focus", schedule);
    window.removeEventListener("blur", schedule);
    window.removeEventListener("cc-panes:history-updated", onHistoryUpdated);
    stopRequest();
    stopPopupRequest();
    stopPopupClosed();
  };
}

function openBotsView(create: boolean) {
  useActivityBarStore.setState({
    appViewMode: "panes",
    activeView: "contacts",
    sidebarVisible: true,
    orchestrationOverlayOpen: false,
  });
  if (create) requestBotCreate();
}

export function useCCChanActions() {
  useEffect(() => {
    const dispose = [
      listenCCChan("ccchan:open-settings", () => {
        navigateToSettings({ paneId: "ccchan" });
        void showMain().catch((error) => console.warn("[ccchan] show settings:", error));
      }),
      listenCCChan<{ sessionId: string }>("ccchan:focus-session", ({ payload }) => {
        void showMain().then(() => focusNotificationSession(payload.sessionId))
          .catch((error) => console.warn("[ccchan] focus session:", error));
      }),
      listenCCChan<{ botId: string }>("ccchan:open-bot-chat", ({ payload }) => {
        void showMain()
          .then(() => botService.list())
          .then((bots) => {
            const bot = bots.find((item) => item.id === payload.botId);
            if (bot) openBotChat(bot);
          })
          .catch((error) => console.warn("[ccchan] open bot chat:", error));
      }),
      listenCCChan<{ create?: boolean }>("ccchan:open-bots", ({ payload }) => {
        void showMain()
          .then(() => openBotsView(Boolean(payload?.create)))
          .catch((error) => console.warn("[ccchan] open bots:", error));
      }),
      listenCCChan<CCChanSettings>("ccchan:settings-updated", ({ payload }) => {
        useCCChanStore.getState().applySettings(payload);
        useSettingsStore.setState((state) => state.settings
          ? { settings: { ...state.settings, ccchan: payload } } : {});
      }),
      startDirectoryPublisher(),
    ];
    return () => dispose.forEach((fn) => fn());
  }, []);
}
