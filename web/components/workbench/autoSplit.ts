/**
 * 自动切段提示（docs/118 §7.8 第 3 条）：窗格里的会话被系统（/clear、新对话）或模型判断
 * 自动切到新任务时，底部提示「窗格 N 自动切到新任务『标题』」，带「定位」「看切换图」「撤销」。
 * 这里放判定与动作；提示本体见 AutoSplitNotice.tsx（文件名刻意不同：大小写不敏感的文件系统上会撞名）。
 */
import i18n from "@/i18n";
import { toast } from "@/components/ui/toast";
import { collectPanels } from "@/lib/paneTree";
import { targetSession } from "@/lib/workbench/threads";
import { workbenchService } from "@/services/workbenchService";
import { usePanesStore } from "@/stores/usePanesStore";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { TabAcrossLayoutsLocation } from "@/stores/panesStoreTypes";
import type { TaskThread } from "@/types/workbench";
import { runWorkbenchAction } from "./workbenchActions";

/** 只提示刚切出来的：重启后、断线重连后才拉到的旧切段不再弹。 */
export const AUTO_SPLIT_RECENT_MS = 2 * 60_000;

/** 用户自己拆的（how = user）不提示：那是他刚做的操作。 */
const AUTO_SPLIT_HOWS: ReadonlySet<string> = new Set(["system", "model"]);

export function isAutoSplit(thread: TaskThread): boolean {
  return Boolean(thread.relations.follows) && AUTO_SPLIT_HOWS.has(thread.relations.split?.how ?? "");
}

/**
 * 相邻两次任务表之间新出现、且刚刚自动切出来的任务。
 * `previousIds` 为 null 表示第一次拿到任务表：只记底不提示（启动时不刷屏）；
 * `notified` 里的任务已经提示过，同一张卡只提示一次。
 */
export function detectAutoSplits(
  previousIds: ReadonlySet<string> | null,
  threads: readonly TaskThread[],
  now: number,
  notified: ReadonlySet<string>,
): TaskThread[] {
  if (!previousIds) return [];
  return threads.filter((thread) => {
    if (previousIds.has(thread.id) || notified.has(thread.id) || !isAutoSplit(thread)) return false;
    const createdAt = Date.parse(thread.createdAt);
    return Number.isFinite(createdAt) && now - createdAt <= AUTO_SPLIT_RECENT_MS;
  });
}

type FindTabBySession = (sessionId: string) => TabAcrossLayoutsLocation | null;

const findInPanes: FindTabBySession = (sessionId) =>
  usePanesStore.getState().findTabBySessionAcrossLayouts(sessionId);

/** 新任务正在用的窗格在所在布局里的序号（从 1 数）；会话不在任何窗格里返回 null。只查找不改布局。 */
export function paneNumberOf(thread: TaskThread, find: FindTabBySession = findInPanes): number | null {
  const session = targetSession(thread);
  if (!session) return null;
  const location = find(session.sessionId);
  if (!location) return null;
  const index = collectPanels(location.tree).findIndex((panel) => panel.id === location.panel.id);
  return index === -1 ? null : index + 1;
}

export function autoSplitMessage(thread: TaskThread, pane: number | null): string {
  return pane === null
    ? i18n.t("workbench:autoSplit.noPane", { title: thread.title })
    : i18n.t("workbench:autoSplit.inPane", { pane, title: thread.title });
}

/** 撤销：把新任务并回它接续的那张卡，再整表重拉。返回是否并成功。 */
export async function undoAutoSplit(thread: TaskThread): Promise<boolean> {
  const target = thread.relations.follows;
  if (!target) return false;
  const merged = await runWorkbenchAction(() => workbenchService.mergeTasks(thread.id, target));
  if (!merged) return false;
  await useWorkbenchStore.getState().load();
  toast.success(i18n.t("workbench:toasts.merged", { title: merged.title }));
  return true;
}
