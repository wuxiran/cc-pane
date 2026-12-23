import { useTranslation } from "react-i18next";
import {
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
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
import { AccelHint, DELETE_ACCEL, accel, onMenuAccelKeyDown } from "./menuAccelerators";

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
      <ContextMenuSubTrigger {...accel("v")}>
        {t("menu.addToCanvas")}
        <AccelHint k="v" />
      </ContextMenuSubTrigger>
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
      <ContextMenuContent data-testid="workbench-pane-menu" onKeyDown={onMenuAccelKeyDown}>
        <ContextMenuItem {...accel("n")} onSelect={() => handlers.onNewTask({ at: target.at })}>{t("menu.newTaskHere")}<AccelHint k="n" /></ContextMenuItem>
        <ContextMenuItem {...accel("z")} onSelect={() => handlers.onNewZone(target.at)}>{t("menu.newZone")}<AccelHint k="z" /></ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem {...accel("t")} onSelect={handlers.onTidy}>{t("menu.tidy")}<AccelHint k="t" /></ContextMenuItem>
        <ContextMenuItem {...accel("f")} onSelect={handlers.onFit}>{t("menu.fit")}<AccelHint k="f" /></ContextMenuItem>
      </ContextMenuContent>
    );
  }

  if (target.kind === "zone") {
    const { zoneId } = target;
    return (
      <ContextMenuContent data-testid="workbench-zone-menu" onKeyDown={onMenuAccelKeyDown}>
        <ContextMenuItem {...accel("n")} onSelect={() => handlers.onNewTask({ at: target.at })}>{t("menu.newTaskInZone")}<AccelHint k="n" /></ContextMenuItem>
        <ContextMenuItem {...accel("r")} onSelect={() => handlers.onEditZone(zoneId)}>{t("menu.renameZone")}<AccelHint k="r" /></ContextMenuItem>
        <ContextMenuItem {...accel("a")} onSelect={() => actions.arrangeZone(zoneId)}>{t("menu.arrangeZone")}<AccelHint k="a" /></ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem {...accel("b")} onSelect={() => actions.bindInside(zoneId)}>{t("menu.bindInside")}<AccelHint k="b" /></ContextMenuItem>
        <ContextMenuItem {...accel("u")} onSelect={() => actions.unbindAll(zoneId)}>{t("menu.unbindAll")}<AccelHint k="u" /></ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem {...accel(DELETE_ACCEL)} className="text-[var(--app-status-danger)]" onSelect={() => actions.removeZone(zoneId)}>
          {t("menu.removeZone")}
          <AccelHint k={DELETE_ACCEL} />
        </ContextMenuItem>
      </ContextMenuContent>
    );
  }

  if (target.kind === "workspace") {
    const { thread } = target;
    return (
      <ContextMenuContent data-testid="workbench-workspace-zone-menu" onKeyDown={onMenuAccelKeyDown}>
        <ContextMenuItem {...accel("n")} onSelect={() => handlers.onNewTask({ sameWorkspaceAs: thread })}>{t("menu.newTaskInWorkspace")}<AccelHint k="n" /></ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem {...accel("t")} onSelect={handlers.onTidy}>{t("menu.tidy")}<AccelHint k="t" /></ContextMenuItem>
      </ContextMenuContent>
    );
  }

  if (target.kind === "selection") {
    const all = target.threads;
    const ids = all.map((thread) => thread.id);
    const canParent = all.length >= 2 && all.every((thread) => thread.relations.children.length === 0);
    return (
      <ContextMenuContent data-testid="workbench-selection-menu" onKeyDown={onMenuAccelKeyDown}>
        <ContextMenuItem
          {...accel("g")}
          onSelect={() => {
            const zoneId = actions.group(ids);
            if (zoneId) handlers.onGrouped(zoneId);
          }}
        >
          {t("selection.group")}
          <AccelHint k="g" />
        </ContextMenuItem>
        <ContextMenuSub>
          <ContextMenuSubTrigger {...accel("a")}>
            {t("menu.arrange")}
            <AccelHint k="a" />
          </ContextMenuSubTrigger>
          <ContextMenuSubContent>
            <ContextMenuItem onSelect={() => actions.arrange(ids, "row")}>{t("selection.arrangeRow")}</ContextMenuItem>
            <ContextMenuItem onSelect={() => actions.arrange(ids, "column")}>{t("selection.arrangeColumn")}</ContextMenuItem>
            <ContextMenuItem onSelect={() => actions.arrange(ids, "grid")}>{t("selection.arrangeGrid")}</ContextMenuItem>
          </ContextMenuSubContent>
        </ContextMenuSub>
        {addToCanvasMenu(ids)}
        {custom && <ContextMenuItem {...accel("k")} onSelect={() => actions.removeFromCanvas(ids)}>{t("menu.removeFromCanvas")}<AccelHint k="k" /></ContextMenuItem>}
        <ContextMenuSeparator />
        <ContextMenuItem {...accel("c")} onSelect={() => handlers.onMarkDone(all)}>{t("menu.markSelectedDone")}<AccelHint k="c" /></ContextMenuItem>
        <ContextMenuItem {...accel("p")} disabled={!canParent} onSelect={() => handlers.onMakeParent(all)}>
          {t("menu.makeParent")}
          <AccelHint k="p" />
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
    <ContextMenuContent data-testid="workbench-card-menu" onKeyDown={onMenuAccelKeyDown}>
      <ContextMenuItem {...accel("g")} onSelect={() => handlers.onTakeMeThere(thread)}>
        {hasLive ? t("menu.takeMeThere") : t("menu.continue")}
        <AccelHint k="g" />
      </ContextMenuItem>
      {live.length > 1 ? (
        <ContextMenuSub>
          <ContextMenuSubTrigger {...accel("t")}>
            {t("menu.popOut")}
            <AccelHint k="t" />
          </ContextMenuSubTrigger>
          <ContextMenuSubContent className="max-w-72">
            {live.map((session) => (
              <ContextMenuItem key={session.sessionId} onSelect={() => void popOutTaskSession(session.sessionId)}>
                {t("menu.sessionLabel", { cli: session.cli, role: t(`roles.${session.role}`) })}
              </ContextMenuItem>
            ))}
          </ContextMenuSubContent>
        </ContextMenuSub>
      ) : (
        <ContextMenuItem {...accel("t")} disabled={thread.sessions.length === 0} onSelect={() => handlers.onPopOut(thread)}>
          {t("menu.popOut")}
          <AccelHint k="t" />
        </ContextMenuItem>
      )}
      <ContextMenuItem {...accel("i")} onSelect={() => handlers.onOpenDetail(thread)}>{t("menu.openDetail")}<AccelHint k="i" /></ContextMenuItem>
      <ContextMenuItem {...accel("s")} data-testid="workbench-menu-schedule" onSelect={() => openScheduleDialog(thread.id)}>{t("schedule.menuSet")}<AccelHint k="s" /></ContextMenuItem>
      <ContextMenuSeparator />
      {isActive && (
        <ContextMenuSub>
          <ContextMenuSubTrigger {...accel("l")} data-testid="workbench-menu-snooze">
            {t("menu.snooze")}
            <AccelHint k="l" />
          </ContextMenuSubTrigger>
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
        <ContextMenuItem {...accel("c")} onSelect={() => handlers.onMarkDone([thread])}>{t("menu.markDone")}<AccelHint k="c" /></ContextMenuItem>
      ) : (
        <ContextMenuItem {...accel("c")} onSelect={() => handlers.onReopen(thread)}>{t("menu.reopen")}<AccelHint k="c" /></ContextMenuItem>
      )}
      <ContextMenuSeparator />
      <ContextMenuItem {...accel("n")} disabled={Boolean(thread.relations.parent)} onSelect={() => handlers.onNewTask({ parent: thread })}>
        {t("menu.newChild")}
        <AccelHint k="n" />
      </ContextMenuItem>
      <ContextMenuItem {...accel("w")} data-testid="workbench-menu-new-sibling" onSelect={() => handlers.onNewTask({ sameWorkspaceAs: thread })}>
        {t("menu.newTaskInWorkspace")}
        <AccelHint k="w" />
      </ContextMenuItem>
      {thread.relations.parent ? (
        <ContextMenuItem {...accel("p")} onSelect={() => handlers.onSetParent(thread, null)}>{t("menu.detach")}<AccelHint k="p" /></ContextMenuItem>
      ) : (
        <ContextMenuSub>
          <ContextMenuSubTrigger {...accel("p")} disabled={candidates.length === 0}>
            {t("menu.setParent")}
            <AccelHint k="p" />
          </ContextMenuSubTrigger>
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
        {...accel("x")}
        disabled={movable.length === 0}
        data-testid="workbench-menu-split"
        onSelect={() => movable[0] && handlers.onSplitSession(thread, movable[0].sessionId)}
      >
        {t("menu.splitSession")}
        <AccelHint k="x" />
      </ContextMenuItem>
      <ContextMenuSub>
        <ContextMenuSubTrigger
          {...accel("m")}
          disabled={movable.length === 0 || moveTargets.length === 0}
          data-testid="workbench-menu-move-session"
        >
          {t("menu.moveSession")}
          <AccelHint k="m" />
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
          <ContextMenuSubTrigger {...accel("z")}>
            {t("menu.moveToZone")}
            <AccelHint k="z" />
          </ContextMenuSubTrigger>
          <ContextMenuSubContent className="max-w-72">
            {sheet.zones.map((zone) => (
              <ContextMenuItem key={zone.id} disabled={zone.id === boundZone} onSelect={() => actions.bind([thread.id], zone.id)}>
                <span className="truncate">{zone.name || t("zones.untitled")}</span>
              </ContextMenuItem>
            ))}
          </ContextMenuSubContent>
        </ContextMenuSub>
      )}
      {boundZone && <ContextMenuItem {...accel("u")} onSelect={() => actions.unbind([thread.id])}>{t("menu.unbind")}<AccelHint k="u" /></ContextMenuItem>}
      {addToCanvasMenu([thread.id])}
      {custom && <ContextMenuItem {...accel("k")} onSelect={() => actions.removeFromCanvas([thread.id])}>{t("menu.removeFromCanvas")}<AccelHint k="k" /></ContextMenuItem>}
      <ContextMenuSeparator />
      <ContextMenuItem {...accel("r")} onSelect={() => handlers.onRefreshDigest(thread)}>{t("menu.refreshDigest")}<AccelHint k="r" /></ContextMenuItem>
      {thread.lifecycle !== "archived" && (
        <ContextMenuItem {...accel("a")} onSelect={() => handlers.onArchive(thread)}>{t("menu.archive")}<AccelHint k="a" /></ContextMenuItem>
      )}
      <ContextMenuSeparator />
      <ContextMenuItem {...accel(DELETE_ACCEL)} className="text-[var(--app-status-danger)]" onSelect={() => handlers.onDelete(thread)}>
        {t("menu.delete")}
        <AccelHint k={DELETE_ACCEL} />
      </ContextMenuItem>
    </ContextMenuContent>
  );
}
