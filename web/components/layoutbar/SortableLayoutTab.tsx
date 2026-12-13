// 布局条上的单个可拖拽布局标签：拖动阈值 8px，点击/双击行为不受影响。
// 舒适档为两行卡片（名称+状态桁 / 绑定+内容类型计数桁），紧凑档为单行；
// 右键菜单含重命名、绑定、密度切换、删除（与 corner 面板的行保持能力对等）。
// 绑定视觉语言：secondary 亮 = 右键显式绑定；tertiary 暗 + ? = 自动派生。
// 选中态是中性浮起面：accent 蓝只表示「运行中」，accent 描边只留给拖放落点。
import { FoldHorizontal, Pencil, Pin, Rows2, Rows3, Star, Trash2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useDndContext } from "@dnd-kit/core";
import { useSortable } from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { LayoutWorkspaceBadge, LayoutWorkspaceMenuItems } from "./LayoutWorkspaceMenu";
import { getLayoutWorkspaceBinding } from "@/utils/layoutWorkspace";
import type { LayoutBarDensity } from "@/stores";
import { usePaneEdgeDropStore } from "@/stores/usePaneEdgeDropStore";
import type { LayoutEntry, LayoutGroup, PaneNode, TerminalStatusInfo } from "@/types";
import LayoutStatusRow from "./LayoutStatusRow";
import LayoutStatusGrid from "./LayoutStatusGrid";
import LayoutTypeCounts from "./LayoutTypeCounts";
import { nonEmptyGroups } from "./layoutTypeSummary";
import type { LayoutTypeSummary } from "./layoutTypeSummary";
import type { LayoutStatusSummary } from "./layoutStatusSummary";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useLayoutGroupAppearance } from "./useWorkspaceAppearance";
import { LayoutCardGroupMenuItems } from "./LayoutGroupMenus";

/** 计数桁是卡片按钮的兄弟节点（避免嵌套 button），绑定名要按桁数给它让位。 */
const TYPE_COUNT_SLOT_PX = 34;

/** 舒适档第二行的绑定标签：manual 亮，derived 暗+问号 */
function LayoutBindingLabel({ layout, rootPane }: { layout: LayoutEntry; rootPane: PaneNode }) {
  const { t } = useTranslation("panes");
  const binding = getLayoutWorkspaceBinding({
    workspaceName: layout.workspaceName,
    rootPane,
  });
  if (!binding) return null;

  const manual = binding.source === "manual";
  return (
    <span
      title={t(manual ? "layoutWorkspaceBadgeManual" : "layoutWorkspaceBadgeDerived", {
        name: binding.workspaceName,
      })}
      data-binding-source={binding.source}
      className="flex min-w-0 items-center gap-1"
      style={{ color: manual ? "var(--app-text-secondary)" : "var(--app-text-tertiary)" }}
    >
      <span className="truncate">
        {binding.workspaceName}
        {manual ? "" : "?"}
      </span>
    </span>
  );
}

export default function SortableLayoutTab({
  layout,
  tree,
  selected,
  tabCount,
  density,
  typeCounts,
  statusSummary,
  statusMap,
  idleLabel,
  densityToggleLabel,
  deletable,
  deleteLabel,
  onSelect,
  onStartRename,
  onRequestDelete,
  onToggleDensity,
  onJumpToTab,
  group = null,
  onCollapseGroup,
  onPin,
}: {
  layout: LayoutEntry;
  tree: PaneNode;
  selected: boolean;
  tabCount: number;
  density: LayoutBarDensity;
  typeCounts: LayoutTypeSummary;
  statusSummary: LayoutStatusSummary;
  statusMap: Map<string, TerminalStatusInfo>;
  idleLabel: string;
  densityToggleLabel: string;
  deletable: boolean;
  deleteLabel: string;
  onSelect: () => void;
  onStartRename: () => void;
  onRequestDelete: () => void;
  onToggleDensity: () => void;
  onJumpToTab: (paneId: string, tabId: string) => void;
  /** 所属手动分组；底部画一条组色线，右键可折叠整组 / 移出分组。 */
  group?: LayoutGroup | null;
  onCollapseGroup?: () => void;
  /** 固定：缩成图标常驻布局条一端。 */
  onPin?: () => void;
}) {
  const { t } = useTranslation("panes");
  const groupKey = group?.id ?? null;
  const groupAppearance = useLayoutGroupAppearance(group);
  // 拖「布局」悬停在本卡片上时的命中区：前 / 合并 / 后（DndPaneProvider 写入）。
  const layoutHint = usePaneEdgeDropStore((s) => s.layoutHint?.overId === layout.id ? s.layoutHint.zone : null);
  const { attributes, listeners, setNodeRef, setActivatorNodeRef, transform, transition, isDragging, isOver } =
    useSortable({
      id: layout.id,
      data: { type: "layout", layoutId: layout.id, kind: layout.kind },
    });

  // 面板区的 tab 与布局条共用同一个 DndContext，所以这里能看到「正在拖 tab」。
  // 星标布局装不了终端 tab，当前布局落回自己是空操作——两者都不给反馈。
  const { active } = useDndContext();
  const draggingTab = active?.data.current?.type === "tab";
  const reserved = layout.kind === "starred";
  const canAcceptTab = draggingTab && !reserved && !selected;
  const dropState = canAcceptTab
    ? (isOver ? "active" : "candidate")
    : layoutHint === "merge" ? "active" : undefined;

  const DensityIcon = density === "comfortable" ? Rows2 : Rows3;
  const statusDots = layout.kind === "starred"
    ? null
    : <LayoutStatusRow rootPane={tree} statusMap={statusMap} />;
  const deleteButton = deletable && !reserved ? (
    <Tooltip><TooltipTrigger asChild><button
      type="button"
      aria-label={deleteLabel}
      className="absolute right-2 top-2 hidden h-3.5 w-3.5 shrink-0 items-center justify-center rounded-sm group-hover:flex hover:bg-[var(--app-hover)] focus-visible:flex focus-visible:outline-none"
      onPointerDown={(event) => event.stopPropagation()}
      onClick={(event) => {
        event.stopPropagation();
        onRequestDelete();
      }}
    >
      <X className="h-3 w-3" />
    </button></TooltipTrigger><TooltipContent>{deleteLabel}</TooltipContent></Tooltip>
  ) : null;

  // The card shell owns the sortable node while the tab button owns keyboard
  // activation. Keeping the count and delete controls as siblings avoids
  // invalid nested <button> markup in the comfortable card.
  const tabButton = (
    <div
      ref={setNodeRef}
      className="group relative flex-shrink-0"
      style={{
        transform: CSS.Transform.toString(transform),
        transition,
        opacity: isDragging ? 0.6 : undefined,
        zIndex: isDragging ? 10 : undefined,
      }}
    >
      <button
        ref={setActivatorNodeRef}
        type="button"
        {...attributes}
        {...listeners}
        role="tab"
        data-layout-id={layout.id}
        aria-selected={selected}
        title={layout.name}
        data-density={density}
        data-drop-target={dropState}
        className={`group flex flex-shrink-0 cursor-default select-none whitespace-nowrap rounded-md border px-3 text-[length:var(--text-row)] transition-[color,background-color,border-color,outline-color] duration-[var(--dur-fast)] ease-[var(--ease-out)] ${
          density === "comfortable"
            ? "h-[44px] min-w-[150px] max-w-[240px] flex-col justify-center py-1 text-left"
            : "h-[30px] items-center gap-1.5 pr-5"
        } ${
          selected ? "" : "hover:bg-[var(--app-hover)]"
        }`}
        style={{
          // outline 常置透明：投放态激活时 outline-color 走 --dur-fast 淡入，
          // 而不是瞬间闪现；取消悬停同样淡出。
          outline: "1px solid transparent",
          outlineOffset: "1px",
          ...(selected
            ? {
                background: "color-mix(in srgb, var(--app-text-primary) 11%, transparent)",
                borderColor: "var(--app-border)",
                color: "var(--app-text-primary)",
                fontWeight: 600,
              }
            : {
                borderColor: "transparent",
                color: "var(--app-text-secondary)",
              }),
          // 落点态叠在选中态之后。悬停时用 accent 实线 + outline，让「可放置」与
          // 「已选中」除颜色外还有形状差异；候选态只给虚线弱提示。
          ...(dropState === "active"
            ? {
                background: "color-mix(in srgb, var(--app-accent) 12%, transparent)",
                borderColor: "var(--app-accent)",
                borderStyle: "solid",
                outline: "1px solid var(--app-accent)",
                outlineOffset: "1px",
              }
            : dropState === "candidate"
              ? {
                  borderColor: "color-mix(in srgb, var(--app-accent) 40%, transparent)",
                  borderStyle: "dashed",
                }
              : null),
        }}
        onClick={onSelect}
        onDoubleClick={onStartRename}
      >
        {density === "comfortable" ? (
          // 两行：①名称 + 状态桁 ②绑定标签 + 计数桁（各桁之和即总数，不再单列总数）。
          <span className="flex w-full min-w-0 flex-col gap-1">
            <span className="flex w-full min-w-0 items-center gap-1.5">
              {layout.kind === "starred" && <Star className="h-3 w-3 shrink-0" aria-hidden />}
              <span
                className="min-w-0 flex-1 overflow-hidden text-ellipsis font-semibold"
                style={selected ? undefined : { color: "var(--app-text-primary)" }}
              >
                {layout.name}
              </span>
              {/* hover 时右移让出删除按钮的位置，静止时状态桁与计数桁右缘对齐 */}
              <span
                className="flex shrink-0 items-center text-[length:var(--text-small)] font-normal leading-none group-focus-within:mr-4 group-hover:mr-4"
                style={{ color: "var(--app-text-tertiary)" }}
              >
                {layout.kind === "starred" ? null : statusSummary.total === 0 ? (
                  <span>{idleLabel}</span>
                ) : (
                  <LayoutStatusGrid summary={statusSummary} />
                )}
              </span>
            </span>
            <span
              className="flex h-[13px] w-full min-w-0 items-center overflow-hidden text-[length:var(--text-small)] leading-none"
              style={{
                color: "var(--app-text-tertiary)",
                paddingRight: nonEmptyGroups(typeCounts).length * TYPE_COUNT_SLOT_PX,
              }}
            >
              <LayoutBindingLabel layout={layout} rootPane={tree} />
            </span>
          </span>
        ) : (
          <>
            {layout.kind === "starred" && <Star className="h-3 w-3 shrink-0" aria-hidden />}
            <span className="max-w-[140px] overflow-hidden text-ellipsis">{layout.name}</span>
            {layout.kind !== "starred" && <LayoutWorkspaceBadge layout={layout} rootPane={tree} mini />}
            {tabCount > 0 ? (
              <span
                className="text-[length:var(--text-caption)] tabular-nums"
                style={{ color: selected ? "inherit" : "var(--app-text-tertiary)" }}
              >
                {tabCount}
              </span>
            ) : null}
            {statusDots}
          </>
        )}
      </button>
      {density === "comfortable" && layout.kind !== "starred" ? (
        <span className="pointer-events-none absolute inset-x-3 bottom-1 z-10 flex h-[13px] min-w-0 items-center justify-end overflow-hidden">
          <span className="pointer-events-auto min-w-0">
            <LayoutTypeCounts summary={typeCounts} onJump={onJumpToTab} />
          </span>
        </span>
      ) : null}
      {deleteButton}
      {layoutHint === "before" || layoutHint === "after" ? (
        <span
          aria-hidden="true"
          data-layout-drop-hint={layoutHint}
          className={`pointer-events-none absolute inset-y-1 w-[2px] rounded-full ${layoutHint === "before" ? "-left-[3px]" : "-right-[3px]"}`}
          style={{ background: "var(--app-accent)" }}
        />
      ) : null}
      {groupKey ? (
        <span
          aria-hidden="true"
          data-layout-group-line={groupKey}
          className="pointer-events-none absolute inset-x-2 -bottom-[3px] h-[2px] rounded-full"
          style={{ background: groupAppearance.color }}
        />
      ) : null}
    </div>
  );

  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>{tabButton}</ContextMenuTrigger>
      <ContextMenuContent className="z-[160] w-44">
        {!reserved ? (
          <>
            <ContextMenuItem onSelect={onStartRename}>
              <Pencil />
              {t("renameLayout")}
            </ContextMenuItem>
            <LayoutWorkspaceMenuItems layout={layout} />
            {onPin ? (
              <ContextMenuItem onSelect={onPin}>
                <Pin />
                {t("pinLayout")}
              </ContextMenuItem>
            ) : null}
            <ContextMenuSeparator />
            <LayoutCardGroupMenuItems layoutId={layout.id} groupId={groupKey} />
            {groupKey && onCollapseGroup ? (
              <ContextMenuItem onSelect={onCollapseGroup}>
                <FoldHorizontal />
                {t("collapseLayoutGroup", { name: groupAppearance.label })}
              </ContextMenuItem>
            ) : null}
            <ContextMenuSeparator />
          </>
        ) : null}
        <ContextMenuItem onSelect={onToggleDensity}>
          <DensityIcon />
          {densityToggleLabel}
        </ContextMenuItem>
        {!reserved ? (
          <>
            <ContextMenuSeparator />
            {/* 走与 hover × 同一条 onRequestDelete —— 删除是顺序敏感的
                （detachOutput/detachExit → killSession → deleteLayout，见
                LayoutDeleteDialog），不能另开一条路径绕过确认对话框。 */}
            <ContextMenuItem
              variant="destructive"
              disabled={!deletable}
              onSelect={() => {
                if (deletable) onRequestDelete();
              }}
            >
              <Trash2 />
              {deletable ? deleteLabel : t("cannotDeleteLastLayout")}
            </ContextMenuItem>
          </>
        ) : null}
      </ContextMenuContent>
    </ContextMenu>
  );
}
