import { useMemo } from "react";
import type { TFunction } from "i18next";
import { toastOk } from "@/lib/feedback";
import { usePanesStore } from "@/stores";
import { collectSessionsReferencedOutsideLayout } from "@/stores/panes/sessionReferences";
import { getPoppedTabs } from "@/services";
import StoppedScheduleList, { type StoppedSchedule } from "@/components/tabSchedules/StoppedScheduleList";
import { eachLayoutTreeWithStarred } from "@/lib/paneTree";
import { activeTabSchedules, useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import type { TabSchedule } from "@/types/tabSchedule";
import {
  collectTabs,
  collectTerminalLeaves,
  collectTerminalSessionIdsWithSavedFromTree,
  collectTerminalTabs,
} from "@/lib/paneSessions";
import { phaseOf } from "@/lib/terminalRuntimePhase";
import { destroySessionsDirectly } from "@/lib/tabLifecycle/destroyPipeline";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import type { LayoutEntry, PaneNode } from "@/types";

/** 布局的实时树：当前布局的真源是 state.rootPane（layouts[i].rootPane 可能滞后）。 */
function liveLayoutTree(layout: LayoutEntry): PaneNode {
  const state = usePanesStore.getState();
  return layout.id === state.currentLayoutId && state.rootPane ? state.rootPane : layout.rootPane;
}

export interface DeleteSummary {
  layout: LayoutEntry;
  sessionIds: string[];
  poppedTabIds: string[];
  sshCount: number;
  restoringCount: number;
}

export function summarizeLayoutDelete(layout: LayoutEntry): DeleteSummary {
  if (layout.kind === "starred") {
    return {
      layout,
      sessionIds: [],
      poppedTabIds: [],
      sshCount: 0,
      restoringCount: 0,
    };
  }
  const tree = liveLayoutTree(layout);
  const tabs = collectTerminalTabs(tree);
  const poppedTabs = getPoppedTabs();
  const poppedTabIds = tabs
    .map((tab) => tab.id)
    .filter((tabId) => poppedTabs.has(tabId));
  let sshCount = 0;
  let restoringCount = 0;

  for (const tab of tabs) {
    if (tab.ssh) sshCount += 1;
    // phaseOf 消费方（docs/78）：restoring 判定含「savedSessionId 已置、
    // 标志未及置位」的窗口——旧写法只看布尔会少算这段。
    if (phaseOf(tab) === "restoring") restoringCount += 1;
    if (tab.terminalRootPane) {
      for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
        if (leaf.ssh) sshCount += 1;
        if (phaseOf(leaf) === "restoring") restoringCount += 1;
      }
    }
  }

  return {
    layout,
    // 杀集必须用含 savedSessionId 的全量口径：恢复中的会话是真实 PTY，
    // 窄口径会让删布局漏杀它们成孤儿（销毁军规见 paneSessions.ts）
    sessionIds: collectTerminalSessionIdsWithSavedFromTree(tree),
    poppedTabIds,
    sshCount,
    restoringCount,
  };
}


/** 删掉这套布局会停下的定时；别的布局里还有同一个标签（星标镜像）的不算。 */
function schedulesStoppedByLayoutDelete(layout: LayoutEntry, schedules: readonly TabSchedule[]): StoppedSchedule[] {
  if (layout.kind === "starred") return [];
  const survivors = new Set<string>();
  eachLayoutTreeWithStarred(usePanesStore.getState(), (tree, entry) => {
    if (entry.id !== layout.id) for (const tab of collectTabs(tree)) survivors.add(tab.id);
  });
  return collectTabs(liveLayoutTree(layout))
    .filter((tab) => !survivors.has(tab.id))
    .flatMap((tab) => activeTabSchedules(tab.id, schedules).map((schedule) => ({ tabTitle: tab.title, schedule })));
}

export default function LayoutDeleteDialog({
  summary,
  onClose,
  t,
}: {
  summary: DeleteSummary | null;
  onClose: () => void;
  t: TFunction<"panes">;
}) {
  const deleteLayout = usePanesStore((s) => s.deleteLayout);

  const summaryItems = useMemo(() => {
    if (!summary) return [];
    return [
      t("layoutDeleteActiveTerminals", { count: summary.sessionIds.length }),
      t("layoutDeletePoppedWindows", { count: summary.poppedTabIds.length }),
      t("layoutDeleteSshRestoring", {
        ssh: summary.sshCount,
        restoring: summary.restoringCount,
      }),
    ];
  }, [summary, t]);

  const schedules = useTabSchedulesStore((s) => s.schedules);
  const stoppedSchedules = useMemo(
    () => summary ? schedulesStoppedByLayoutDelete(summary.layout, schedules) : [],
    [summary, schedules],
  );

  async function confirmDelete() {
    if (!summary) return;
    const { layout } = summary;
    try {
      // 回收统一走销毁管线（detach 全部 → kill 全部 → 关弹出窗口 →
      // 附属清理），本组件不再自己编排顺序。整层删除的树操作仍由 deleteLayout
      // 一步完成——逐 tab splice 会制造 N 个中间树状态与 notify 风暴。
      //
      // 杀集 = summary.sessionIds（打开对话框时的实时树，用户看到的数字）∪ 确认
      // 时刻的实时树：对话框打开后冷恢复把 S 换成 R，R 也必须进杀集。
      // 其他布局仍引用的会话（同一 PTY 被两处引用）：确认时刻重算，不杀、不 detach。
      const keepAlive = collectSessionsReferencedOutsideLayout(usePanesStore.getState(), layout.id);
      const sessionIds = [...new Set([
        ...summary.sessionIds,
        ...(layout.kind === "starred" ? [] : collectTerminalSessionIdsWithSavedFromTree(liveLayoutTree(layout))),
      ])];
      await destroySessionsDirectly(sessionIds, summary.poppedTabIds, "delete-layout", {
        protectSessionIds: keepAlive,
        keepAliveSessionIds: keepAlive,
      });
      deleteLayout(layout.id);
      toastOk(t("layoutDeleted", { name: layout.name }));
    } finally {
      onClose();
    }
  }

  return (
    <Dialog open={summary !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("deleteLayoutTitle", { name: summary?.layout.name ?? "" })}</DialogTitle>
          <DialogDescription>{t("deleteLayoutDescription")}</DialogDescription>
        </DialogHeader>
        <div className="space-y-3 text-sm" style={{ color: "var(--app-text-secondary)" }}>
          <ul className="space-y-1 rounded-md border p-3" style={{ borderColor: "var(--app-border)" }}>
            {summaryItems.map((item) => (
              <li key={item}>{item}</li>
            ))}
          </ul>
          <StoppedScheduleList entries={stoppedSchedules} hint={t("layoutHint", { ns: "tabSchedules" })} />
        </div>
        <DialogFooter>
          <Button variant="secondary" onClick={onClose}>
            {t("cancel", { ns: "common" })}
          </Button>
          <Button variant="destructive" onClick={confirmDelete}>
            {t("confirmDeleteLayout")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
