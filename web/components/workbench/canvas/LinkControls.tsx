/**
 * 连线的两个小界面：连好后选种类的小框（默认流程），以及右键线的菜单（删除 / 改种类）。
 */
import { useTranslation } from "react-i18next";
import { ContextMenuContent, ContextMenuItem, ContextMenuSeparator } from "@/components/ui/context-menu";
import { cn } from "@/lib/utils";
import type { WorkbenchLinkKind } from "@/types/workbench";
import { EDITABLE_LINK_KINDS, LINK_COLORS, type LinkEdgeData } from "./linkEdges";
import type { PendingLink } from "./useCanvasLinks";

interface LinkKindPopoverProps {
  pending: PendingLink;
  onPick: (kind: WorkbenchLinkKind) => void;
  onCancel: () => void;
}

/** 连好后弹出：选流程 / 父子 / 关联。Esc 或「取消」放弃这条线。 */
export function LinkKindPopover({ pending, onPick, onCancel }: LinkKindPopoverProps) {
  const { t } = useTranslation("workbench");
  return (
    <div
      role="dialog"
      aria-label={t("links.chooseKind")}
      data-testid="workbench-link-kind"
      className="absolute z-30 flex min-w-36 -translate-x-full flex-col gap-0.5 rounded-md border border-[var(--app-border)] bg-[var(--app-panel-bg)] p-1 shadow-md"
      style={{ left: Math.max(pending.x - 12, 150), top: Math.max(pending.y, 8) }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.stopPropagation();
          onCancel();
        }
      }}
    >
      <div className="px-2 py-0.5 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{t("links.chooseKind")}</div>
      {EDITABLE_LINK_KINDS.map((kind, index) => (
        <button
          key={kind}
          type="button"
          autoFocus={index === 0}
          data-kind={kind}
          className={cn(
            "flex items-center gap-2 rounded px-2 py-1 text-left text-[length:var(--text-small)] text-[var(--app-text-primary)]",
            "hover:bg-[var(--app-hover)] focus-visible:bg-[var(--app-hover)] focus-visible:outline-none",
          )}
          onClick={() => onPick(kind)}
        >
          <span className="size-2 shrink-0 rounded-full" style={{ background: LINK_COLORS[kind] }} aria-hidden="true" />
          <span className="font-semibold">{t(`links.kind.${kind}`)}</span>
          <span className="truncate text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{t(`links.kindHint.${kind}`)}</span>
        </button>
      ))}
      <button
        type="button"
        className="rounded px-2 py-1 text-left text-[length:var(--text-caption)] text-[var(--app-text-secondary)] hover:bg-[var(--app-hover)]"
        onClick={onCancel}
      >
        {t("links.cancel")}
      </button>
    </div>
  );
}

interface LinkContextMenuProps {
  link: LinkEdgeData;
  onDelete: (linkId: string) => void;
  onChangeKind: (linkId: string, kind: WorkbenchLinkKind) => void;
}

/** 右键一条线：删除连线 / 改为其他种类。 */
export function LinkContextMenu({ link, onDelete, onChangeKind }: LinkContextMenuProps) {
  const { t } = useTranslation("workbench");
  return (
    <ContextMenuContent data-testid="workbench-link-menu">
      <ContextMenuItem className="text-[var(--app-status-danger)]" onSelect={() => onDelete(link.linkId)}>
        {t("links.delete")}
      </ContextMenuItem>
      <ContextMenuSeparator />
      {EDITABLE_LINK_KINDS.filter((kind) => kind !== link.kind).map((kind) => (
        <ContextMenuItem key={kind} onSelect={() => onChangeKind(link.linkId, kind)}>
          {t("links.changeTo", { kind: t(`links.kind.${kind}`) })}
        </ContextMenuItem>
      ))}
    </ContextMenuContent>
  );
}
