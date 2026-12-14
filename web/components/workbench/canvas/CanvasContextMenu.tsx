import { useTranslation } from "react-i18next";
import {
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import { parentCandidates } from "@/lib/workbench/threads";
import type { XY } from "@/lib/workbench/canvasLayout";
import type { TaskThread } from "@/types/workbench";

export type MenuTarget =
  | { kind: "pane"; at: XY }
  | { kind: "card"; thread: TaskThread }
  | { kind: "selection"; threads: TaskThread[] };

export interface CanvasMenuHandlers {
  onNewTask: (options: { at?: XY; parent?: TaskThread }) => void;
  onTidy: () => void;
  onFit: () => void;
  onTakeMeThere: (thread: TaskThread) => void;
  onOpenDetail: (thread: TaskThread) => void;
  onSetParent: (thread: TaskThread, parentId: string | null) => void;
  onMarkDone: (threads: TaskThread[]) => void;
  onReopen: (thread: TaskThread) => void;
  onArchive: (thread: TaskThread) => void;
  onRefreshDigest: (thread: TaskThread) => void;
  onDelete: (thread: TaskThread) => void;
  onMakeParent: (threads: TaskThread[]) => void;
}

interface CanvasContextMenuProps extends CanvasMenuHandlers {
  target: MenuTarget | null;
  threads: readonly TaskThread[];
}

const MAX_PARENT_ITEMS = 12;

/** 画布右键菜单（docs/118 §7.1）：空白处 / 单张卡 / 多选三种内容。 */
export function CanvasContextMenu({ target, threads, ...handlers }: CanvasContextMenuProps) {
  const { t } = useTranslation("workbench");
  if (!target) return null;

  if (target.kind === "pane") {
    return (
      <ContextMenuContent data-testid="workbench-pane-menu">
        <ContextMenuItem onSelect={() => handlers.onNewTask({ at: target.at })}>{t("menu.newTaskHere")}</ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem onSelect={handlers.onTidy}>{t("menu.tidy")}</ContextMenuItem>
        <ContextMenuItem onSelect={handlers.onFit}>{t("menu.fit")}</ContextMenuItem>
      </ContextMenuContent>
    );
  }

  if (target.kind === "selection") {
    const all = target.threads;
    const canParent = all.length >= 2 && all.every((thread) => thread.relations.children.length === 0);
    return (
      <ContextMenuContent data-testid="workbench-selection-menu">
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
  const hasLive = thread.sessions.some((session) => session.alive);
  return (
    <ContextMenuContent data-testid="workbench-card-menu">
      <ContextMenuItem onSelect={() => handlers.onTakeMeThere(thread)}>
        {hasLive ? t("menu.takeMeThere") : t("menu.continue")}
      </ContextMenuItem>
      <ContextMenuItem onSelect={() => handlers.onOpenDetail(thread)}>{t("menu.openDetail")}</ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem
        disabled={Boolean(thread.relations.parent)}
        onSelect={() => handlers.onNewTask({ parent: thread })}
      >
        {t("menu.newChild")}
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
      <ContextMenuSeparator />
      {isActive ? (
        <ContextMenuItem onSelect={() => handlers.onMarkDone([thread])}>{t("menu.markDone")}</ContextMenuItem>
      ) : (
        <ContextMenuItem onSelect={() => handlers.onReopen(thread)}>{t("menu.reopen")}</ContextMenuItem>
      )}
      <ContextMenuItem onSelect={() => handlers.onRefreshDigest(thread)}>{t("menu.refreshDigest")}</ContextMenuItem>
      {thread.lifecycle !== "archived" && (
        <ContextMenuItem onSelect={() => handlers.onArchive(thread)}>{t("menu.archive")}</ContextMenuItem>
      )}
      <ContextMenuSeparator />
      <ContextMenuItem
        className="text-[var(--app-status-danger)]"
        onSelect={() => handlers.onDelete(thread)}
      >
        {t("menu.delete")}
      </ContextMenuItem>
    </ContextMenuContent>
  );
}
