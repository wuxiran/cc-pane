// 布局手动分组的右键菜单项：
// - 布局卡片：新建分组 / 移出分组 / 移到分组 ▸ …
// - 组头：重命名 / 颜色 / 折叠·展开 / 解散分组
// 实际改动都走 layoutGroupCommands，与拖放共用同一套规则。
import { Eraser, FolderInput, FolderMinus, FolderPlus, FoldHorizontal, Pencil, Ungroup, UnfoldHorizontal } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  ContextMenuItem,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import WorkspaceColorDot from "@/components/sidebar/WorkspaceColorDot";
import { useShallow } from "zustand/react/shallow";
import { useLayoutGroupsStore, useLayoutUiStore, usePanesStore } from "@/stores";
import { WORKSPACE_COLORS, type LayoutGroup, type WorkspaceColor } from "@/types";
import {
  createLayoutGroupFor,
  dissolveLayoutGroup,
  leaveLayoutGroup,
  moveLayoutToGroup,
  recolorLayoutGroup,
} from "./layoutGroupCommands";
import { useLayoutGroupAppearance } from "./useWorkspaceAppearance";
import { resolveLayoutGroups, stripIdsOf } from "./layoutGroupModel";

const COLOR_LABEL_KEYS = {
  red: "workspaceColorRed",
  amber: "workspaceColorAmber",
  green: "workspaceColorGreen",
  blue: "workspaceColorBlue",
  purple: "workspaceColorPurple",
  pink: "workspaceColorPink",
  cyan: "workspaceColorCyan",
  gray: "workspaceColorGray",
} as const satisfies Record<WorkspaceColor, string>;

function GroupTargetItem({ group, onSelect }: { group: LayoutGroup; onSelect: () => void }) {
  const { label, color } = useLayoutGroupAppearance(group);
  return (
    <ContextMenuItem onSelect={onSelect}>
      <span aria-hidden="true" className="size-2 shrink-0 rounded-full" style={{ background: color }} />
      <span className="min-w-0 flex-1 truncate">{label}</span>
    </ContextMenuItem>
  );
}

/** 布局卡片右键：分组相关菜单项。 */
export function LayoutCardGroupMenuItems({ layoutId, groupId }: { layoutId: string; groupId: string | null }) {
  const { t } = useTranslation("panes");
  // 只列条内可见的组（读时规范化后的）：成员全被固定 / 已删除的组选了也是空操作。
  const stored = useLayoutGroupsStore((s) => s.layoutGroups);
  const pinnedIds = useLayoutUiStore((s) => s.pinnedLayoutIds);
  const stripIds = usePanesStore(useShallow((s) => stripIdsOf({ layouts: s.layouts, pinnedIds })));
  const targets = resolveLayoutGroups(stored, stripIds).filter((group) => group.id !== groupId);
  return (
    <>
      <ContextMenuItem onSelect={() => createLayoutGroupFor(layoutId)}>
        <FolderPlus />
        {t("layoutGroupNew")}
      </ContextMenuItem>
      {groupId ? (
        <ContextMenuItem onSelect={() => leaveLayoutGroup(layoutId)}>
          <FolderMinus />
          {t("layoutGroupLeave")}
        </ContextMenuItem>
      ) : null}
      {targets.length > 0 ? (
        <ContextMenuSub>
          <ContextMenuSubTrigger>
            <FolderInput />
            {t("layoutGroupMoveTo")}
          </ContextMenuSubTrigger>
          <ContextMenuSubContent className="z-[170] max-h-64 w-48 overflow-y-auto">
            {targets.map((group) => (
              <GroupTargetItem key={group.id} group={group} onSelect={() => moveLayoutToGroup(layoutId, group.id)} />
            ))}
          </ContextMenuSubContent>
        </ContextMenuSub>
      ) : null}
    </>
  );
}

/** 组头右键：重命名 / 颜色 / 折叠·展开 / 解散。 */
export function LayoutGroupChipMenuItems({
  group,
  label,
  onRename,
  onToggle,
}: {
  group: LayoutGroup;
  label: string;
  onRename: () => void;
  onToggle: (collapsed: boolean) => void;
}) {
  const { t } = useTranslation("panes");
  const { t: tSidebar } = useTranslation("sidebar");
  return (
    <>
      <ContextMenuItem onSelect={onRename}>
        <Pencil />
        {t("layoutGroupRename")}
      </ContextMenuItem>
      <div role="group" aria-label={t("layoutGroupColor")} className="flex items-center justify-between px-2 py-1.5">
        {WORKSPACE_COLORS.map((color) => (
          <ContextMenuItem
            key={color}
            aria-label={tSidebar(COLOR_LABEL_KEYS[color])}
            aria-current={group.color === color ? "true" : undefined}
            onSelect={() => recolorLayoutGroup(group.id, color)}
            className={`size-5 justify-center rounded-full p-0 ${group.color === color ? "ring-1 ring-[var(--app-accent)]" : ""}`}
          >
            <WorkspaceColorDot color={color} size="md" />
          </ContextMenuItem>
        ))}
        {group.workspaceName ? (
          <ContextMenuItem
            disabled={!group.color}
            aria-label={t("layoutGroupColorReset")}
            onSelect={() => useLayoutGroupsStore.getState().setLayoutGroups(
              useLayoutGroupsStore.getState().layoutGroups.map((item) =>
                item.id === group.id ? { ...item, color: undefined } : item),
            )}
            className="size-5 justify-center rounded-full p-0"
          >
            <Eraser className="size-3" />
          </ContextMenuItem>
        ) : null}
      </div>
      <ContextMenuItem onSelect={() => onToggle(!group.collapsed)}>
        {group.collapsed ? <UnfoldHorizontal /> : <FoldHorizontal />}
        {t(group.collapsed ? "expandLayoutGroup" : "collapseLayoutGroup", { name: label })}
      </ContextMenuItem>
      <ContextMenuItem variant="destructive" onSelect={() => dissolveLayoutGroup(group.id)}>
        <Ungroup />
        {t("layoutGroupDissolve")}
      </ContextMenuItem>
    </>
  );
}
