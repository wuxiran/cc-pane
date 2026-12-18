import { useTranslation } from "react-i18next";
import {
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuShortcut,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import { parentCandidates, sortForDisplay } from "@/lib/workbench/threads";
import { currentSessions, snoozedUntil, type SnoozeChoice } from "@/lib/workbench/snooze";
import { ALL_CANVAS_ID, type CanvasSheet } from "@/lib/workbench/canvasBook";
import type { XY } from "@/lib/workbench/canvasLayout";
import type { TaskThread } from "@/types/workbench";
import { popOutTaskSession } from "../workbenchActions";
import { openScheduleDialog } from "../schedule/scheduleDialogStore";
import type { CanvasActions } from "./useCanvasActions";
import { MOD_KEY } from "./shortcuts";

export type MenuTarget =
  | { kind: "pane"; at: XY }
  | { kind: "card"; thread: TaskThread }
  | { kind: "selection"; threads: TaskThread[] }
  | { kind: "zone"; zoneId: string; at: XY }
  /** 按工作空间自动分的区域（虚线框「工作空间 xxx」）；thread = 区域里任一张卡，用来带出工作空间 */
  | { kind: "workspace"; thread: TaskThread };

export interface NewTaskOptions {
  at?: XY;
  /** 新建子任务 */
  parent?: TaskThread;
  /** 新建平行任务：与这张卡同工作空间（同机器），不挂父任务 */
  sameWorkspaceAs?: TaskThread;
}

export interface CanvasMenuHandlers {
  onNewTask: (options: NewTaskOptions) => void;
  onNewZone: (at: XY) => void;
  onEditZone: (zoneId: string) => void;
  onGrouped: (zoneId: string) => void;
  onTidy: () => void;
  onFit: () => void;
  onTakeMeThere: (thread: TaskThread) => void;
  /** 弹出终端；会话已关就先续上再弹 */
  onPopOut: (thread: TaskThread) => void;
  onOpenDetail: (thread: TaskThread) => void;
  onSetParent: (thread: TaskThread, parentId: string | null) => void;
  onMarkDone: (threads: TaskThread[]) => void;
  onReopen: (thread: TaskThread) => void;
  onArchive: (thread: TaskThread) => void;
  onRefreshDigest: (thread: TaskThread) => void;
  onDelete: (thread: TaskThread) => void;
  onMakeParent: (threads: TaskThread[]) => void;
  onSnooze: (thread: TaskThread, choice: SnoozeChoice | null) => void;
  onSplitSession: (thread: TaskThread, sessionId: string) => void;
  onMoveSession: (sessionId: string, target: TaskThread) => void;
}

interface CanvasContextMenuProps extends CanvasMenuHandlers {
  target: MenuTarget | null;
  /** 全部任务（设父任务 / 移会话的候选不限于当前画布） */
  threads: readonly TaskThread[];
  sheet: CanvasSheet;
  sheets: readonly CanvasSheet[];
  actions: CanvasActions;
}

const MAX_PARENT_ITEMS = 12;
const MAX_MOVE_TARGETS = 12;

/** 画布右键菜单（docs/118 §7.1）：空白处 / 区域框 / 单张卡 / 多选四种内容。 */
export function CanvasContextMenu({ target, threads, sheet, sheets, actions, ...handlers }: CanvasContextMenuProps) {
  const { t } = useTranslation("workbench");
  if (!target) return null;
  const custom = sheet.id !== ALL_CANVAS_ID;
  const otherSheets = sheets.filter((item) => item.id !== ALL_CANVAS_ID && item.id !== sheet.id);

  const addToCanvasMenu = (ids: string[]) => (
    <ContextMenuSub>
      <ContextMenuSubTrigger>{t("menu.addToCanvas")}</ContextMenuSubTrigger>
      <ContextMenuSubContent className="max-w-72">
        {otherSheets.map((item) => (
          <ContextMenuItem key={item.id} onSelect={() => actions.addToCanvas(ids, item.id)}>
            <span className="truncate">{item.name || t("canvases.untitled")}</span>
          </ContextMenuItem>
        ))}
        {otherSheets.length > 0 && <ContextMenuSeparator />}
        <ContextMenuItem onSelect={() => actions.addToCanvas(ids, null)}>{t("canvases.newWithSelection")}</ContextMenuItem>
      </ContextMenuSubContent>
    </ContextMenuSub>
  );

  if (target.kind === "pane") {
    return (
      <ContextMenuContent data-testid="workbench-pane-menu">
        <ContextMenuItem onSelect={() => handlers.onNewTask({ at: target.at })}>{t("menu.newTaskHere")}</ContextMenuItem>
        <ContextMenuItem onSelect={() => handlers.onNewZone(target.at)}>{t("menu.newZone")}</ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem onSelect={handlers.onTidy}>{t("menu.tidy")}</ContextMenuItem>
        <ContextMenuItem onSelect={handlers.onFit}>{t("menu.fit")}</ContextMenuItem>
      </ContextMenuContent>
    );
  }

  if (target.kind === "zone") {
    const { zoneId } = target;
    return (
      <ContextMenuContent data-testid="workbench-zone-menu">
        <ContextMenuItem onSelect={() => handlers.onNewTask({ at: target.at })}>{t("menu.newTaskInZone")}</ContextMenuItem>
        <ContextMenuItem onSelect={() => handlers.onEditZone(zoneId)}>{t("menu.renameZone")}</ContextMenuItem>
        <ContextMenuItem onSelect={() => actions.arrangeZone(zoneId)}>{t("menu.arrangeZone")}</ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem onSelect={() => actions.bindInside(zoneId)}>{t("menu.bindInside")}</ContextMenuItem>
        <ContextMenuItem onSelect={() => actions.unbindAll(zoneId)}>{t("menu.unbindAll")}</ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem className="text-[var(--app-status-danger)]" onSelect={() => actions.removeZone(zoneId)}>
          {t("menu.removeZone")}
        </ContextMenuItem>
      </ContextMenuContent>
    );
  }

  if (target.kind === "workspace") {
    const { thread } = target;
    return (
      <ContextMenuContent data-testid="workbench-workspace-zone-menu">
        <ContextMenuItem onSelect={() => handlers.onNewTask({ sameWorkspaceAs: thread })}>{t("menu.newTaskInWorkspace")}</ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem onSelect={handlers.onTidy}>{t("menu.tidy")}</ContextMenuItem>
      </ContextMenuContent>
    );
  }

  if (target.kind === "selection") {
    const all = target.threads;
    const ids = all.map((thread) => thread.id);
    const canParent = all.length >= 2 && all.every((thread) => thread.relations.children.length === 0);
    return (
      <ContextMenuContent data-testid="workbench-selection-menu">
        <ContextMenuItem
          onSelect={() => {
            const zoneId = actions.group(ids);
            if (zoneId) handlers.onGrouped(zoneId);
          }}
        >
          {t("selection.group")}
          <ContextMenuShortcut>{`${MOD_KEY}G`}</ContextMenuShortcut>
        </ContextMenuItem>
        <ContextMenuSub>
          <ContextMenuSubTrigger>{t("menu.arrange")}</ContextMenuSubTrigger>
          <ContextMenuSubContent>
            <ContextMenuItem onSelect={() => actions.arrange(ids, "row")}>{t("selection.arrangeRow")}</ContextMenuItem>
            <ContextMenuItem onSelect={() => actions.arrange(ids, "column")}>{t("selection.arrangeColumn")}</ContextMenuItem>
            <ContextMenuItem onSelect={() => actions.arrange(ids, "grid")}>{t("selection.arrangeGrid")}</ContextMenuItem>
          </ContextMenuSubContent>
        </ContextMenuSub>
        {addToCanvasMenu(ids)}
        {custom && <ContextMenuItem onSelect={() => actions.removeFromCanvas(ids)}>{t("menu.removeFromCanvas")}</ContextMenuItem>}
        <ContextMenuSeparator />
        <ContextMenuItem onSelect={() => handlers.onMarkDone(all)}>{t("menu.markSelectedDone")}</ContextMenuItem>
        <ContextMenuItem disabled={!canParent} onSelect={() => handlers.onMakeParent(all)}>
          {t("menu.makeParent")}
        </ContextMenuItem>
      </ContextMenuContent>
    );
  }

  const thread = target.thread;
  const candidates = parentCandidates(threads, thread).slice(0, MAX_PARENT_ITEMS);
  const isActive = thread.lifecycle === "active";
  const live = thread.sessions.filter((session) => session.alive);
  const hasLive = live.length > 0;
  const snoozed = snoozedUntil(thread);
  const movable = currentSessions(thread);
  const moveTargets = sortForDisplay(threads)
    .filter((item) => item.id !== thread.id && item.lifecycle === "active")
    .slice(0, MAX_MOVE_TARGETS);
  const boundZone = sheet.bindings[thread.id];

  const moveTargetItems = (sessionId: string) =>
    moveTargets.map((item) => (
      <ContextMenuItem key={item.id} onSelect={() => handlers.onMoveSession(sessionId, item)}>
        <span className="truncate">{item.title}</span>
      </ContextMenuItem>
    ));

  return (
    <ContextMenuContent data-testid="workbench-card-menu">
      <ContextMenuItem onSelect={() => handlers.onTakeMeThere(thread)}>
        {hasLive ? t("menu.takeMeThere") : t("menu.continue")}
      </ContextMenuItem>
      {live.length > 1 ? (
        <ContextMenuSub>
          <ContextMenuSubTrigger>{t("menu.popOut")}</ContextMenuSubTrigger>
          <ContextMenuSubContent className="max-w-72">
            {live.map((session) => (
              <ContextMenuItem key={session.sessionId} onSelect={() => void popOutTaskSession(session.sessionId)}>
                {t("menu.sessionLabel", { cli: session.cli, role: t(`roles.${session.role}`) })}
              </ContextMenuItem>
            ))}
          </ContextMenuSubContent>
        </ContextMenuSub>
      ) : (
        <ContextMenuItem disabled={thread.sessions.length === 0} onSelect={() => handlers.onPopOut(thread)}>
          {t("menu.popOut")}
        </ContextMenuItem>
      )}
      <ContextMenuItem onSelect={() => handlers.onOpenDetail(thread)}>{t("menu.openDetail")}</ContextMenuItem>
      <ContextMenuItem data-testid="workbench-menu-schedule" onSelect={() => openScheduleDialog(thread.id)}>{t("schedule.menuSet")}</ContextMenuItem>
      <ContextMenuSeparator />
      {isActive && (
        <ContextMenuSub>
          <ContextMenuSubTrigger data-testid="workbench-menu-snooze">{t("menu.snooze")}</ContextMenuSubTrigger>
          <ContextMenuSubContent>
            <ContextMenuItem onSelect={() => handlers.onSnooze(thread, "hour")}>{t("menu.snoozeHour")}</ContextMenuItem>
            <ContextMenuItem onSelect={() => handlers.onSnooze(thread, "morning")}>{t("menu.snoozeMorning")}</ContextMenuItem>
            {snoozed && (
              <>
                <ContextMenuSeparator />
                <ContextMenuItem onSelect={() => handlers.onSnooze(thread, null)}>{t("menu.unsnooze")}</ContextMenuItem>
              </>
            )}
          </ContextMenuSubContent>
        </ContextMenuSub>
      )}
      {isActive ? (
        <ContextMenuItem onSelect={() => handlers.onMarkDone([thread])}>{t("menu.markDone")}</ContextMenuItem>
      ) : (
        <ContextMenuItem onSelect={() => handlers.onReopen(thread)}>{t("menu.reopen")}</ContextMenuItem>
      )}
      <ContextMenuSeparator />
      <ContextMenuItem disabled={Boolean(thread.relations.parent)} onSelect={() => handlers.onNewTask({ parent: thread })}>
        {t("menu.newChild")}
      </ContextMenuItem>
      <ContextMenuItem data-testid="workbench-menu-new-sibling" onSelect={() => handlers.onNewTask({ sameWorkspaceAs: thread })}>
        {t("menu.newTaskInWorkspace")}
      </ContextMenuItem>
      {thread.relations.parent ? (
        <ContextMenuItem onSelect={() => handlers.onSetParent(thread, null)}>{t("menu.detach")}</ContextMenuItem>
      ) : (
        <ContextMenuSub>
          <ContextMenuSubTrigger disabled={candidates.length === 0}>{t("menu.setParent")}</ContextMenuSubTrigger>
          <ContextMenuSubContent className="max-w-72">
            {candidates.length === 0 ? (
              <ContextMenuItem disabled>{t("menu.noParentCandidates")}</ContextMenuItem>
            ) : (
              candidates.map((candidate) => (
                <ContextMenuItem key={candidate.id} onSelect={() => handlers.onSetParent(thread, candidate.id)}>
                  <span className="truncate">{candidate.title}</span>
                </ContextMenuItem>
              ))
            )}
          </ContextMenuSubContent>
        </ContextMenuSub>
      )}
      <ContextMenuItem
        disabled={movable.length === 0}
        data-testid="workbench-menu-split"
        onSelect={() => movable[0] && handlers.onSplitSession(thread, movable[0].sessionId)}
      >
        {t("menu.splitSession")}
      </ContextMenuItem>
      <ContextMenuSub>
        <ContextMenuSubTrigger disabled={movable.length === 0 || moveTargets.length === 0} data-testid="workbench-menu-move-session">
          {t("menu.moveSession")}
        </ContextMenuSubTrigger>
        <ContextMenuSubContent className="max-w-72">
          {movable.length === 1
            ? moveTargetItems(movable[0].sessionId)
            : movable.map((session) => (
                <ContextMenuSub key={session.sessionId}>
                  <ContextMenuSubTrigger>
                    {t("menu.sessionLabel", { cli: session.cli, role: t(`roles.${session.role}`) })}
                  </ContextMenuSubTrigger>
                  <ContextMenuSubContent className="max-w-72">{moveTargetItems(session.sessionId)}</ContextMenuSubContent>
                </ContextMenuSub>
              ))}
        </ContextMenuSubContent>
      </ContextMenuSub>
      <ContextMenuSeparator />
      {sheet.zones.length > 0 && (
        <ContextMenuSub>
          <ContextMenuSubTrigger>{t("menu.moveToZone")}</ContextMenuSubTrigger>
          <ContextMenuSubContent className="max-w-72">
            {sheet.zones.map((zone) => (
              <ContextMenuItem key={zone.id} disabled={zone.id === boundZone} onSelect={() => actions.bind([thread.id], zone.id)}>
                <span className="truncate">{zone.name || t("zones.untitled")}</span>
              </ContextMenuItem>
            ))}
          </ContextMenuSubContent>
        </ContextMenuSub>
      )}
      {boundZone && <ContextMenuItem onSelect={() => actions.unbind([thread.id])}>{t("menu.unbind")}</ContextMenuItem>}
      {addToCanvasMenu([thread.id])}
      {custom && <ContextMenuItem onSelect={() => actions.removeFromCanvas([thread.id])}>{t("menu.removeFromCanvas")}</ContextMenuItem>}
      <ContextMenuSeparator />
      <ContextMenuItem onSelect={() => handlers.onRefreshDigest(thread)}>{t("menu.refreshDigest")}</ContextMenuItem>
      {thread.lifecycle !== "archived" && (
        <ContextMenuItem onSelect={() => handlers.onArchive(thread)}>{t("menu.archive")}</ContextMenuItem>
      )}
      <ContextMenuSeparator />
      <ContextMenuItem className="text-[var(--app-status-danger)]" onSelect={() => handlers.onDelete(thread)}>
        {t("menu.delete")}
      </ContextMenuItem>
    </ContextMenuContent>
  );
}
