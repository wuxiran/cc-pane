import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ArchiveRestore, Plus, X } from "lucide-react";
import InlineRename from "@/components/ui/InlineRename";
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from "@/components/ui/context-menu";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";
import { ALL_CANVAS_ID, type CanvasBook, type CanvasSheet } from "@/lib/workbench/canvasBook";

interface CanvasTabsProps {
  book: CanvasBook;
  onSwitch: (id: string) => void;
  onCreate: (name: string) => string;
  onRename: (id: string, name: string) => void;
  onClose: (id: string) => void;
  onRestore: (id: string) => void;
}

/** 画布多标签（docs/118 §7.1）：「全部任务」固定在第一位、不能关；其它画布可新建 / 改名 / 关闭（进回收站）。 */
export function CanvasTabs({ book, onSwitch, onCreate, onRename, onClose, onRestore }: CanvasTabsProps) {
  const { t } = useTranslation("workbench");
  const [editing, setEditing] = useState<{ id: string; value: string } | null>(null);

  const nameOf = (sheet: CanvasSheet) => (sheet.id === ALL_CANVAS_ID ? t("canvases.all") : sheet.name || t("canvases.untitled"));

  const createNew = () => {
    const name = t("canvases.defaultName", { index: book.sheets.length });
    const id = onCreate(name);
    setEditing({ id, value: name });
  };

  const confirmRename = () => {
    if (editing) onRename(editing.id, editing.value);
    setEditing(null);
  };

  return (
    <div className="flex min-w-0 items-center gap-0.5" role="tablist" aria-label={t("canvases.label")} data-testid="workbench-canvas-tabs">
      {book.sheets.map((sheet) => {
        const active = sheet.id === book.activeId;
        const fixed = sheet.id === ALL_CANVAS_ID;
        const count = sheet.taskIds === null ? null : sheet.taskIds.length;
        if (editing?.id === sheet.id) {
          return (
            <InlineRename
              key={sheet.id}
              value={editing.value}
              onChange={(value) => setEditing({ id: sheet.id, value })}
              onConfirm={confirmRename}
              onCancel={() => setEditing(null)}
              className="h-6 w-32 rounded-md border border-[var(--app-accent)] bg-[var(--app-panel-bg)] px-2 text-[length:var(--text-small)] text-[var(--app-text-primary)] outline-none"
            />
          );
        }
        const tab = (
          <div
            key={sheet.id}
            className={cn(
              "group flex h-6 max-w-44 items-center rounded-md border text-[length:var(--text-small)]",
              active
                ? "border-[var(--app-border)] bg-[var(--app-panel-bg)] text-[var(--app-text-primary)] shadow-sm"
                : "border-transparent text-[var(--app-text-secondary)] hover:bg-[var(--app-hover)]",
            )}
          >
            <button
              type="button"
              role="tab"
              aria-selected={active}
              data-testid={`workbench-canvas-tab-${sheet.id}`}
              className="flex min-w-0 items-center gap-1 px-2"
              onClick={() => onSwitch(sheet.id)}
              onDoubleClick={() => !fixed && setEditing({ id: sheet.id, value: sheet.name })}
            >
              <span className="truncate">{nameOf(sheet)}</span>
              {count !== null && <span className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{count}</span>}
            </button>
            {!fixed && (
              <button
                type="button"
                aria-label={t("canvases.close", { name: nameOf(sheet) })}
                data-testid={`workbench-canvas-close-${sheet.id}`}
                className="mr-1 rounded p-0.5 text-[var(--app-text-tertiary)] opacity-0 hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)] focus-visible:opacity-100 group-hover:opacity-100"
                onClick={() => onClose(sheet.id)}
              >
                <X className="size-3" aria-hidden="true" />
              </button>
            )}
          </div>
        );
        if (fixed) return tab;
        return (
          <ContextMenu key={sheet.id}>
            <ContextMenuTrigger asChild>{tab}</ContextMenuTrigger>
            <ContextMenuContent>
              <ContextMenuItem onSelect={() => setEditing({ id: sheet.id, value: sheet.name })}>{t("canvases.rename")}</ContextMenuItem>
              <ContextMenuItem onSelect={() => onClose(sheet.id)}>{t("canvases.closeShort")}</ContextMenuItem>
            </ContextMenuContent>
          </ContextMenu>
        );
      })}
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            aria-label={t("canvases.new")}
            data-testid="workbench-canvas-add"
            className="flex size-6 items-center justify-center rounded-md text-[var(--app-text-secondary)] hover:bg-[var(--app-hover)]"
          >
            <Plus className="size-3.5" aria-hidden="true" />
          </button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start">
          <DropdownMenuItem onSelect={createNew}>
            <Plus className="size-3.5" aria-hidden="true" />
            {t("canvases.new")}
          </DropdownMenuItem>
          {book.closed.length > 0 && (
            <>
              <DropdownMenuSeparator />
              <DropdownMenuLabel>{t("canvases.trash")}</DropdownMenuLabel>
              {book.closed.map((sheet) => (
                <DropdownMenuItem key={sheet.id} onSelect={() => onRestore(sheet.id)}>
                  <ArchiveRestore className="size-3.5" aria-hidden="true" />
                  {t("canvases.restore", { name: nameOf(sheet) })}
                </DropdownMenuItem>
              ))}
            </>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}
