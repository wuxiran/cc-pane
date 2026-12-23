/**
 * 「带我去」与「继续」（docs/118 §7.3）：跳到任务所在的布局与窗格；会话都关了就续上原会话。
 * 只查找、不修改布局（docs/118 §8）。
 */
import i18n from "@/i18n";
import { toast } from "@/components/ui/toast";
import { focusNotificationSession, popOutOrFocusNotificationSession } from "@/components/notifications/notificationActions";
import { focusTab } from "@/hooks/useFocusTab";
import { asTabId } from "@/types/ids";
import { terminalService } from "@/services/terminalService";
import { workbenchService } from "@/services/workbenchService";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { useModulePrefsStore } from "@/stores/useModulePrefsStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { useRightDockStore } from "@/stores/useRightDockStore";
import { useWorkbenchStore, type WorkbenchFocusView } from "@/stores/useWorkbenchStore";
import { isUnseen } from "@/lib/workbench/seen";
import { collectPanels, collectTerminalLeaves, eachLayoutTreeWithStarred } from "@/lib/paneTree";
import { resumableSession, targetSession } from "@/lib/workbench/threads";
import { findThreadTab, indexTerminalTabs } from "@/lib/workbench/taskTabs";
import type { OpenTerminalOptions } from "@/types";
import { isWorkbenchShownInDock } from "./workbenchDock";
import type { TaskThread } from "@/types/workbench";

export type OpenTerminal = (opts: OpenTerminalOptions) => void;

export type TakeMeThereResult = "focused" | "resumed" | "unavailable";

function reportError(error: unknown): void {
  const message = error instanceof Error ? error.message : String(error);
  toast.error(i18n.t("workbench:errors.actionFailed", { message }));
}

/** 标记看过（清「待验收」）。失败只记不弹，不打断跳转。 */
export function markSeen(sessionId: string): void {
  void workbenchService.markSeen(sessionId).catch(() => undefined);
}

/**
 * 「待验收」收掉：把撑着它的会话都标成看过。会话可能已经关了（没有窗格可聚焦），
 * 父任务的待验收也可能来自子任务的会话，所以不能只标跳转到的那一个。
 */
export async function acknowledgeReview(thread: TaskThread): Promise<void> {
  if (thread.needsYou?.kind !== "review") return;
  const ids = new Set(
    thread.sessions
      .filter((session) => session.role === "main" && session.range.to === null && isUnseen(session))
      .map((session) => session.sessionId),
  );
  if (thread.needsYou.sessionId) ids.add(thread.needsYou.sessionId);
  await runWorkbenchAction(() => Promise.all([...ids].map((id) => workbenchService.markSeen(id))));
}

/** 给 `openTerminal` 的 `onLaunchId`：把这次启动登记到卡上（10 分钟认领仍是兜底）。 */
export function bindLaunchToTask(taskId: string): (launchId: string) => void {
  return (launchId) => {
    void workbenchService.expectLaunch(taskId, launchId).catch((error) => {
      console.warn("[workbench] expect launch failed:", error);
    });
  };
}

/**
 * 会话都关了：用最近一个可续接的会话 resume；没有就在原项目里用同一个 CLI 开新会话。
 * 还没开始过的手建卡：先重开认领窗口，新会话提交第一句话时认领这张卡（而不是另建一张）。
 */
export async function continueTask(
  thread: TaskThread,
  openTerminal: OpenTerminal | undefined,
  onLaunch?: (launchId: string) => void,
  initialPrompt?: string,
): Promise<TakeMeThereResult> {
  if (!openTerminal) {
    toast.error(i18n.t("workbench:errors.noLiveSession"));
    return "unavailable";
  }
  const resumable = resumableSession(thread);
  const last = thread.sessions[thread.sessions.length - 1];
  const cliTool = resumable?.cli ?? last?.cli ?? thread.pendingCli ?? undefined;
  if (thread.sessions.length === 0 && thread.pendingCli) {
    const rearmed = await runWorkbenchAction(() => workbenchService.updateTask(thread.id, { pendingCli: thread.pendingCli! }));
    if (!rearmed) return "unavailable";
  }
  openTerminal({
    path: thread.project.path,
    workspaceName: thread.project.workspace ?? undefined,
    // 从工作台续上的会话落到这个工作空间自己的布局（没有就建），不跟着当前布局走
    layoutPlacement: "workspace",
    cliTool,
    resumeId: resumable?.resumeId ?? undefined,
    ...(initialPrompt ? { initialPrompt } : {}),
    onLaunchId: (launchId) => {
      bindLaunchToTask(thread.id)(launchId);
      onLaunch?.(launchId);
    },
  });
  useActivityBarStore.getState().setAppViewMode("panes");
  return "resumed";
}

export type SendToTaskResult = "sent" | "resumed" | "unavailable";

/**
 * 详情面板里直接输入：会话还活着就把文字提交给它（留在工作台，不跳走）；
 * 都关了就续上原会话，并把这段文字当第一句话发过去。
 */
export async function sendToTask(
  thread: TaskThread,
  text: string,
  openTerminal: OpenTerminal | undefined,
): Promise<SendToTaskResult> {
  const prompt = text.trim();
  if (!prompt) return "unavailable";
  const session = targetSession(thread);
  if (session) {
    try {
      await terminalService.submitToSession(session.sessionId, prompt);
      noteSent(thread, session.sessionId, prompt);
      markSeen(session.sessionId);
      void acknowledgeReview(thread);
      toast.success(i18n.t("workbench:toasts.sentToSession"));
      return "sent";
    } catch (error) {
      reportError(error);
      return "unavailable";
    }
  }
  const result = await continueTask(thread, openTerminal, undefined, prompt);
  if (result === "resumed") noteSent(thread, null, prompt);
  return result === "resumed" ? "resumed" : "unavailable";
}

/** 发出去的话立刻进脉络（不等 CLI 回报；回报同一句时后端去重）。记失败不影响发送。 */
function noteSent(thread: TaskThread, sessionId: string | null, prompt: string): void {
  void workbenchService.noteSentPrompt(thread.id, sessionId, prompt).catch(() => undefined);
}

/** 带我去：聚焦任务正在用的窗格（跨布局 / 弹出窗口都能跳），并在那里显示回顾横幅。 */
export async function takeMeThere(thread: TaskThread, openTerminal?: OpenTerminal): Promise<TakeMeThereResult> {
  const session = targetSession(thread);
  if (session) {
    try {
      if (await focusNotificationSession(session.sessionId)) {
        markSeen(session.sessionId);
        void acknowledgeReview(thread);
        useWorkbenchStore.getState().showRecap({
          taskId: thread.id,
          sessionId: session.sessionId,
          title: thread.title,
          stoppedAt: thread.digest?.stoppedAt ?? thread.progress.now ?? null,
          question: thread.needsYou && !thread.needsYou.fromChild ? thread.needsYou.question || null : null,
        });
        return "focused";
      }
    } catch (error) {
      reportError(error);
      return "unavailable";
    }
  }
  // 会话没在跑，但它的标签还留在某个布局里（例如没打开的布局里的标签）：去那个布局，标签在那里恢复
  const tabId = findTaskTab(thread);
  if (tabId && focusTab(asTabId(tabId), { switchAppView: true, focusContent: true })) {
    void acknowledgeReview(thread);
    return "focused";
  }
  return continueTask(thread, openTerminal);
}

/** 任务的会话标签（任何布局里，含没打开的布局）；找不到返回 null。 */
export function findTaskTab(thread: TaskThread): string | null {
  return findThreadTab(thread, indexTerminalTabs(usePanesStore.getState()))?.tabId ?? null;
}

/** 跳到某个会话所在的窗格（worker 小条用）；窗格找不到时退回弹出独立终端。 */
export async function focusTaskSession(sessionId: string): Promise<void> {
  try {
    if (await focusNotificationSession(sessionId)) {
      markSeen(sessionId);
      return;
    }
  } catch (error) {
    reportError(error);
    return;
  }
  await popOutTaskSession(sessionId);
}

/** 把任务的某个会话弹成独立终端窗口；人留在画布上，不切布局。 */
export async function popOutTaskSession(sessionId: string): Promise<void> {
  if (await popOutOrFocusNotificationSession(sessionId, i18n.getFixedT(null, "notifications"))) markSeen(sessionId);
  else toast.error(i18n.t("workbench:errors.noLiveSession"));
}

const RESUME_WAIT_MS = 20_000;
const RESUME_POLL_MS = 200;

/** 续接出来的会话：同一次启动，或同一个对话被放回桌面；旧会话 id 不算。 */
export function findResumedSession(launchId: string | null, resumeId: string | null, old: ReadonlySet<string>): string | null {
  let found: string | null = null;
  eachLayoutTreeWithStarred(usePanesStore.getState(), (tree) => {
    for (const panel of collectPanels(tree)) {
      for (const tab of panel.tabs) {
        for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
          if (!leaf.sessionId || old.has(leaf.sessionId)) continue;
          if ((launchId && leaf.launchId === launchId) || (resumeId && leaf.resumeId === resumeId)) found ??= leaf.sessionId;
        }
      }
    }
  });
  return found;
}

/** 弹出任务的终端：会话还在就直接弹；已经关了就先续上，等终端起来再弹，然后回到画布。 */
export async function popOutTask(thread: TaskThread, openTerminal: OpenTerminal | undefined): Promise<void> {
  const live = thread.sessions.find((session) => session.alive);
  if (live) return popOutTaskSession(live.sessionId);
  const view = useActivityBarStore.getState().appViewMode;
  const old = new Set(thread.sessions.map((session) => session.sessionId));
  const resumeId = resumableSession(thread)?.resumeId ?? null;
  let launchId: string | null = null;
  if ((await continueTask(thread, openTerminal, (id) => (launchId = id))) !== "resumed") return;
  const deadline = Date.now() + RESUME_WAIT_MS;
  while (Date.now() < deadline) {
    const sessionId = findResumedSession(launchId, resumeId, old);
    if (sessionId) {
      await popOutTaskSession(sessionId);
      // 续接时必须切到分屏终端才会启动；等待期间用户自己切走了就不动
      if (useActivityBarStore.getState().appViewMode === "panes") useActivityBarStore.getState().setAppViewMode(view);
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, RESUME_POLL_MS));
  }
}

/**
 * 打开工作台；给了任务就让画布飞到那张卡，给了视图就先切过去（例如切换图）。
 * 右侧面板正显示着工作台时就在那里飞，不再把主区切到首页（首页那层此时只是占位）。
 */
export function openWorkbench(taskId?: string, view?: WorkbenchFocusView): void {
  const store = useWorkbenchStore.getState();
  if (taskId) store.requestFocus(taskId, view);
  if (isWorkbenchShownInDock(useRightDockStore.getState(), useModulePrefsStore.getState().preferences)) return;
  store.setHomeMode("workbench");
  useActivityBarStore.getState().setAppViewMode("home");
}

/** 统一的错误提示包装：工作台里的写操作失败都走它。 */
export async function runWorkbenchAction<T>(action: () => Promise<T>): Promise<T | null> {
  try {
    return await action();
  } catch (error) {
    reportError(error);
    return null;
  }
}
