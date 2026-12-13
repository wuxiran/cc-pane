// 布局条的手动分组头（Chrome 标签组式）。
// 展开态：一枚带分组颜色的小标签，点一下把整组收起。
// 折叠态：一叠错开的卡片（组名 + 数量 + 组内最紧急状态），点开弹出组内布局列表，
// 可直接切换或展开分组。右键：重命名 / 颜色 / 折叠·展开 / 解散（LayoutGroupChipMenuItems）。
// 组头本身是 sortable：拖动 = 整组搬动；别的布局拖上来左半 = 放到组前，右半 = 入组
// （规则见 layoutStripReorder）。8px 激活距离（DndPaneProvider 的 PointerSensor）内
// 的按下抬起仍是普通点击。
import { useEffect, useRef, useState, type ReactElement, type ReactNode } from "react";
import { useSortable } from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import { ChevronsLeftRight } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { TERMINAL_STATUS_PRESENTATION } from "@/lib/statusPresentation";
import type { LayoutBarDensity } from "@/stores";
import { usePaneEdgeDropStore } from "@/stores/usePaneEdgeDropStore";
import type { PaneNode, TerminalStatusInfo } from "@/types";
import { deriveLayoutStatusSummary, mostUrgentLayoutStatus, type LayoutStatusSummary } from "./layoutStatusSummary";
import type { LayoutStripGroup } from "./layoutStripGroups";
import LayoutSwitchList from "./LayoutSwitchList";
import { layoutGroupDndId } from "./layoutStripReorder";
import { renameLayoutGroup } from "./layoutGroupCommands";
import { LayoutGroupChipMenuItems } from "./LayoutGroupMenus";
import { useLayoutGroupAppearance } from "./useWorkspaceAppearance";

function sumSummaries(summaries: LayoutStatusSummary[]): LayoutStatusSummary {
  return summaries.reduce((total, item) => ({
    running: total.running + item.running,
    waitingInput: total.waitingInput + item.waitingInput,
    blocked: total.blocked + item.blocked,
    idle: total.idle + item.idle,
    total: total.total + item.total,
  }), { running: 0, waitingInput: 0, blocked: 0, idle: 0, total: 0 });
}

export default function LayoutGroupChip({
  group,
  density,
  currentLayoutId,
  liveRootPane,
  statusMap,
  onToggle,
  onSelectLayout,
}: {
  group: LayoutStripGroup;
  density: LayoutBarDensity;
  currentLayoutId: string;
  liveRootPane: PaneNode;
  statusMap: Map<string, TerminalStatusInfo>;
  onToggle: (collapsed: boolean) => void;
  onSelectLayout: (layoutId: string) => void;
}) {
  const { t } = useTranslation("panes");
  const { label, color } = useLayoutGroupAppearance(group.meta);
  const [open, setOpen] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [draftName, setDraftName] = useState("");
  const renameRef = useRef<HTMLInputElement | null>(null);
  const renameCancelled = useRef(false);
  useEffect(() => {
    if (renaming) renameRef.current?.select();
  }, [renaming]);
  const count = group.members.length;
  const urgent = mostUrgentLayoutStatus(sumSummaries(group.members.map((layout) =>
    deriveLayoutStatusSummary(layout.id === currentLayoutId ? liveRootPane : layout.rootPane, statusMap))));
  const urgentColor = urgent ? TERMINAL_STATUS_PRESENTATION[urgent.status].colorToken : null;
  const toggleLabel = t(group.collapsed ? "expandLayoutGroup" : "collapseLayoutGroup", { name: label });
  const dndId = layoutGroupDndId(group.key);
  const { listeners, setNodeRef, transform, transition, isDragging } = useSortable({
    id: dndId,
    data: { type: "layout-group", groupId: group.key },
    disabled: renaming,
  });
  const hintZone = usePaneEdgeDropStore((s) => s.layoutHint?.overId === dndId ? s.layoutHint.zone : null);
  // 外包一层承载 sortable 节点与指针监听（pointerdown 从内部按钮冒泡上来），
  // 不铺 attributes，免得给按钮外再套一层 role=button。
  const sortableShell = (children: ReactNode) => (
    <div
      ref={setNodeRef}
      data-layout-group-shell={group.key}
      data-drop-hint={hintZone ?? undefined}
      className="relative flex flex-shrink-0 items-center rounded-md"
      style={{
        transform: CSS.Transform.toString(transform),
        transition,
        opacity: isDragging ? 0.6 : undefined,
        zIndex: isDragging ? 10 : undefined,
        outline: hintZone === "merge" ? `1px solid ${color}` : undefined,
        outlineOffset: "2px",
      }}
      {...listeners}
    >
      {hintZone === "before" || hintZone === "after" ? (
        <span
          aria-hidden="true"
          className={`pointer-events-none absolute inset-y-0 w-[2px] rounded-full ${hintZone === "before" ? "-left-1" : "-right-1"}`}
          style={{ background: "var(--app-accent)" }}
        />
      ) : null}
      {children}
    </div>
  );

  function commitRename() {
    if (!renaming || renameCancelled.current) return;
    renameLayoutGroup(group.key, draftName);
    setRenaming(false);
  }

  if (renaming) {
    return (
      <input
        ref={renameRef}
        aria-label={t("layoutGroupRename")}
        data-layout-group-rename={group.key}
        value={draftName}
        placeholder={label}
        onChange={(event) => setDraftName(event.target.value)}
        onBlur={commitRename}
        onKeyDown={(event) => {
          if (event.key === "Enter") commitRename();
          if (event.key === "Escape") {
            renameCancelled.current = true;
            setRenaming(false);
          }
        }}
        className="h-[22px] w-24 flex-shrink-0 rounded-full border px-2 text-[length:var(--text-micro)] outline-none"
        style={{ borderColor: color, background: "var(--app-panel-bg)", color: "var(--app-text-primary)" }}
      />
    );
  }

  const menu = (trigger: ReactElement) => (
    <ContextMenu>
      <ContextMenuTrigger asChild>{trigger}</ContextMenuTrigger>
      <ContextMenuContent className="z-[160] w-52">
        <LayoutGroupChipMenuItems
          group={group.meta}
          label={label}
          onRename={() => {
            renameCancelled.current = false;
            setDraftName(group.meta.name ?? "");
            setRenaming(true);
          }}
          onToggle={onToggle}
        />
      </ContextMenuContent>
    </ContextMenu>
  );

  if (!group.collapsed) {
    return sortableShell(menu(
      <button
        type="button"
        data-layout-group={group.key}
        data-collapsed="false"
        title={toggleLabel}
        aria-label={toggleLabel}
        aria-expanded
        onClick={() => onToggle(true)}
        className="flex h-[22px] max-w-[120px] flex-shrink-0 items-center gap-1 rounded-full px-2 text-[length:var(--text-micro)] font-semibold transition-colors duration-[var(--dur-fast)] focus-visible:outline-2 focus-visible:outline-[var(--app-accent)]"
        style={{
          color,
          background: `color-mix(in srgb, ${color} 14%, transparent)`,
        }}
      >
        <span className="truncate">{label}</span>
      </button>,
    ));
  }

  // 折叠态：两层错开的「底牌」画出一叠卡片的厚度，最上面一张放内容。
  const height = density === "comfortable" ? 40 : 26;
  const layer = (offset: number, opacity: number) => (
    <span
      aria-hidden="true"
      className="pointer-events-none absolute inset-0 rounded-md border"
      style={{
        transform: `translate(${offset}px, ${-offset}px)`,
        borderColor: `color-mix(in srgb, ${color} 40%, var(--app-border))`,
        background: "var(--app-panel-bg)",
        opacity,
      }}
    />
  );
  return sortableShell(
    <Popover open={open} onOpenChange={setOpen}>
      {menu(
        <PopoverTrigger asChild>
          <button
            type="button"
            data-layout-group={group.key}
            data-collapsed="true"
            aria-label={t("layoutGroupCollapsedLabel", { name: label, count })}
            title={t("layoutGroupCollapsedLabel", { name: label, count })}
            className="group/deck relative mr-1.5 mt-1.5 flex-shrink-0 rounded-md focus-visible:outline-2 focus-visible:outline-[var(--app-accent)]"
            style={{ height }}
          >
            {layer(5, 0.55)}
            {layer(2.5, 0.8)}
            <span
              className="relative flex h-full items-center gap-1.5 rounded-md border px-2.5 text-[length:var(--text-row)] transition-colors duration-[var(--dur-fast)] group-hover/deck:bg-[var(--app-hover)]"
              style={{
                borderColor: `color-mix(in srgb, ${color} 55%, var(--app-border))`,
                background: "var(--app-panel-bg)",
                color: "var(--app-text-primary)",
              }}
            >
              <span aria-hidden="true" className="size-2 shrink-0 rounded-full" style={{ background: color }} />
              <span className="max-w-[96px] truncate font-medium">{label}</span>
              <span
                className="rounded px-1 text-[length:var(--text-micro)] font-semibold tabular-nums"
                style={{ color, background: `color-mix(in srgb, ${color} 14%, transparent)` }}
              >
                {count}
              </span>
              {urgentColor ? (
                <span
                  data-group-status={urgent?.bucket}
                  aria-hidden="true"
                  className="size-1.5 shrink-0 rounded-full"
                  style={{ background: urgentColor }}
                />
              ) : null}
            </span>
          </button>
        </PopoverTrigger>,
      )}
      <PopoverContent align="start" className="z-[160] w-64 p-1">
        <LayoutSwitchList
          sections={[{ key: group.key, members: group.members }]}
          hideHeaders
          currentLayoutId={currentLayoutId}
          liveRootPane={liveRootPane}
          statusMap={statusMap}
          onSelect={(layoutId) => {
            setOpen(false);
            onSelectLayout(layoutId);
          }}
        />
        <div className="my-1 h-px" style={{ background: "var(--app-border)" }} />
        <button
          type="button"
          className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-[length:var(--text-row)] hover:bg-[var(--app-hover)]"
          style={{ color: "var(--app-text-secondary)" }}
          onClick={() => {
            setOpen(false);
            onToggle(false);
          }}
        >
          <ChevronsLeftRight className="size-3.5" aria-hidden="true" />
          {t("expandLayoutGroup", { name: label })}
        </button>
      </PopoverContent>
    </Popover>,
  );
}
