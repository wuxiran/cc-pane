import { useTranslation } from "react-i18next";
import { NodeToolbar, Position } from "@xyflow/react";
import {
  CheckCheck,
  FolderInput,
  GalleryHorizontal,
  GalleryVertical,
  Grid2x2,
  Group,
  Link2,
  Link2Off,
  ListTree,
  Ungroup,
} from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ALL_CANVAS_ID, commonZone, type CanvasSheet } from "@/lib/workbench/canvasBook";
import type { TaskThread } from "@/types/workbench";
import type { CanvasActions } from "./useCanvasActions";
import { MOD_KEY } from "./shortcuts";

interface SelectionToolbarProps {
  /** 选中的卡（≥2 才显示） */
  threads: TaskThread[];
  sheet: CanvasSheet;
  sheets: readonly CanvasSheet[];
  actions: CanvasActions;
  onGrouped: (zoneId: string) => void;
  onMakeParent: (threads: TaskThread[]) => void;
  onMarkDone: (threads: TaskThread[]) => void;
}

const ICON = "size-4";
const SEPARATOR = <span className="mx-1 h-5 w-px bg-[var(--app-border)]" aria-hidden="true" />;

/** 多选工具条（docs/118「多选、圈选与成组」）：选中两张以上时浮在选区上方。思路借鉴 wb/try-neon。 */
export function SelectionToolbar({ threads, sheet, sheets, actions, onGrouped, onMakeParent, onMarkDone }: SelectionToolbarProps) {
  const { t } = useTranslation("workbench");
  const ids = threads.map((thread) => thread.id);
  const shared = commonZone(sheet, ids);
  const anyBound = ids.some((id) => sheet.bindings[id]);
  const targets = sheets.filter((item) => item.id !== ALL_CANVAS_ID && item.id !== sheet.id);
  return (
    <NodeToolbar nodeId={ids} isVisible={ids.length >= 2} position={Position.Top} offset={14}>
      <div
        data-testid="workbench-selection-toolbar"
        className="flex items-center gap-0.5 rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] p-1 shadow-md"
      >
        <span className="px-1.5 text-[length:var(--text-caption)] text-[var(--app-text-secondary)]">
          {t("selection.count", { count: ids.length })}
        </span>
        {SEPARATOR}
        <IconTooltipButton
          label={t("selection.group")}
          kbd={`${MOD_KEY}G`}
          onClick={() => {
            const zoneId = actions.group(ids);
            if (zoneId) onGrouped(zoneId);
          }}
        >
          <Group className={ICON} />
        </IconTooltipButton>
        {shared && (
          <IconTooltipButton label={t("selection.ungroup")} kbd={`${MOD_KEY}⇧G`} onClick={() => actions.ungroup(shared)}>
            <Ungroup className={ICON} />
          </IconTooltipButton>
        )}
        {sheet.zones.length > 0 && (
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <IconTooltipButton label={t("selection.bindTo")}>
                <Link2 className={ICON} />
              </IconTooltipButton>
            </DropdownMenuTrigger>
            <DropdownMenuContent>
              {sheet.zones.map((zone) => (
                <DropdownMenuItem key={zone.id} onSelect={() => actions.bind(ids, zone.id)}>
                  {zone.name || t("zones.untitled")}
                </DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
        )}
        {anyBound && (
          <IconTooltipButton label={t("selection.unbind")} onClick={() => actions.unbind(ids)}>
            <Link2Off className={ICON} />
          </IconTooltipButton>
        )}
        {SEPARATOR}
        <IconTooltipButton label={t("selection.arrangeRow")} onClick={() => actions.arrange(ids, "row")}>
          <GalleryHorizontal className={ICON} />
        </IconTooltipButton>
        <IconTooltipButton label={t("selection.arrangeColumn")} onClick={() => actions.arrange(ids, "column")}>
          <GalleryVertical className={ICON} />
        </IconTooltipButton>
        <IconTooltipButton label={t("selection.arrangeGrid")} onClick={() => actions.arrange(ids, "grid")}>
          <Grid2x2 className={ICON} />
        </IconTooltipButton>
        {SEPARATOR}
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <IconTooltipButton label={t("selection.addToCanvas")}>
              <FolderInput className={ICON} />
            </IconTooltipButton>
          </DropdownMenuTrigger>
          <DropdownMenuContent>
            {targets.map((item) => (
              <DropdownMenuItem key={item.id} onSelect={() => actions.addToCanvas(ids, item.id)}>
                {item.name || t("canvases.untitled")}
              </DropdownMenuItem>
            ))}
            {targets.length > 0 && <DropdownMenuSeparator />}
            <DropdownMenuItem onSelect={() => actions.addToCanvas(ids, null)}>{t("canvases.newWithSelection")}</DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        <IconTooltipButton label={t("selection.makeParent")} onClick={() => onMakeParent(threads)}>
          <ListTree className={ICON} />
        </IconTooltipButton>
        <IconTooltipButton label={t("selection.markAllDone")} onClick={() => onMarkDone(threads)}>
          <CheckCheck className={ICON} />
        </IconTooltipButton>
      </div>
    </NodeToolbar>
  );
}
