/**
 * 自动切段的底部提示（docs/118 §7.8 第 3 条）。走全局唯一的 toast：提示行本身只带一个
 * 操作按钮，这里把「定位」「看切换图」「撤销」三个按钮放进说明行。
 */
import { useEffect, useRef, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "@/components/ui/toast";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { TaskThread } from "@/types/workbench";
import { openWorkbench } from "./workbenchActions";
import { autoSplitMessage, detectAutoSplits, paneNumberOf, undoAutoSplit } from "./autoSplit";

/** 带「撤销」，比普通提示留久一点；指针悬停、键盘焦点在行内时 toast 自己会暂停计时。 */
export const AUTO_SPLIT_TOAST_MS = 10_000;

export function autoSplitToastId(taskId: string): string {
  return `workbench-auto-split:${taskId}`;
}

function NoticeButton({ onClick, children }: { onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      className="rounded-md border border-[var(--app-border)] px-2 py-0.5 text-[length:var(--text-small)] font-medium text-[var(--app-text-primary)] transition-colors hover:bg-[var(--app-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function AutoSplitActions({ thread, toastId }: { thread: TaskThread; toastId: string }) {
  const { t } = useTranslation("workbench");
  const run = (action: () => void) => () => {
    toast.dismiss(toastId);
    action();
  };
  return (
    <div role="group" aria-label={t("autoSplit.actions")} className="mt-1.5 flex flex-wrap gap-1.5">
      <NoticeButton onClick={run(() => openWorkbench(thread.id, "canvas"))}>{t("autoSplit.locate")}</NoticeButton>
      <NoticeButton onClick={run(() => openWorkbench(thread.id, "switch"))}>{t("autoSplit.showSwitch")}</NoticeButton>
      <NoticeButton onClick={run(() => void undoAutoSplit(thread))}>{t("autoSplit.undo")}</NoticeButton>
    </div>
  );
}

export function showAutoSplitNotice(thread: TaskThread): void {
  const id = autoSplitToastId(thread.id);
  toast.info(autoSplitMessage(thread, paneNumberOf(thread)), {
    id,
    duration: AUTO_SPLIT_TOAST_MS,
    description: <AutoSplitActions thread={thread} toastId={id} />,
  });
}

/** 挂在 WorkbenchBackground：比较相邻两次任务表，新出现的自动切段各提示一次。 */
export function useAutoSplitNotice(): void {
  const threads = useWorkbenchStore((s) => s.threads);
  const loaded = useWorkbenchStore((s) => s.loaded);
  const previousIds = useRef<Set<string> | null>(null);
  const notified = useRef(new Set<string>());

  useEffect(() => {
    if (!loaded) return;
    const fresh = detectAutoSplits(previousIds.current, threads, Date.now(), notified.current);
    previousIds.current = new Set(threads.map((thread) => thread.id));
    for (const thread of fresh) {
      notified.current.add(thread.id);
      showAutoSplitNotice(thread);
    }
  }, [loaded, threads]);
}
