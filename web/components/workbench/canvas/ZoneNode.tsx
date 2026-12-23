import { memo } from "react";
import type { Node, NodeProps } from "@xyflow/react";
import { useTranslation } from "react-i18next";
import { Plus } from "lucide-react";
import { cn } from "@/lib/utils";
import type { ZoneKind } from "@/lib/workbench/zoning";
import { SEARCH_HIT_COLOR } from "../stateStyle";

export interface ZoneData extends Record<string, unknown> {
  label: string;
  /** 工作空间 / 布局 / 不在布局里（按布局分区时） */
  kind?: ZoneKind;
  count: number;
  far: boolean;
  /** 搜索命中这个区域名：彩色实线框 */
  searchHit?: boolean;
  /** 在这个工作空间新建平行任务（同工作空间、无父任务）；缺省不显示「+」 */
  onNewTask?: () => void;
}

export type ZoneNodeType = Node<ZoneData, "zone">;

/** 自动区域（按工作空间或按布局）：虚线外框 + 标题栏（拖标题栏整体移动区域内的卡）。 */
function ZoneNodeImpl({ data, width, height }: NodeProps<ZoneNodeType>) {
  const { t } = useTranslation("workbench");
  return (
    <div
      data-testid="workbench-zone"
      data-search-hit={data.searchHit || undefined}
      className={cn(
        "pointer-events-none relative rounded-xl",
        data.searchHit ? "border-2 border-solid" : "border border-dashed border-[var(--app-border)]",
      )}
      style={{
        width,
        height,
        background: data.searchHit
          ? `color-mix(in srgb, ${SEARCH_HIT_COLOR} 8%, transparent)`
          : "color-mix(in srgb, var(--app-hover) 40%, transparent)",
        borderColor: data.searchHit ? SEARCH_HIT_COLOR : undefined,
      }}
    >
      <div className="workbench-zone-handle pointer-events-auto absolute left-0 right-0 top-0 flex h-[30px] cursor-grab items-center gap-2 px-3 active:cursor-grabbing">
        {data.kind !== "none" && (
          <span className="rounded border border-[var(--app-border)] px-1 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
            {data.kind === "layout" ? t("zoneTagLayout") : t("zoneTag")}
          </span>
        )}
        <span
          className="truncate font-semibold text-[var(--app-text-secondary)]"
          style={{ fontSize: data.far ? "var(--text-display)" : "var(--text-small)" }}
        >
          {data.label}
        </span>
        <span className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{data.count}</span>
        {data.onNewTask && (
          <button
            type="button"
            data-testid="workbench-zone-new-task"
            className="nodrag ml-auto flex h-5 w-5 shrink-0 items-center justify-center rounded text-[var(--app-text-tertiary)] hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)]"
            title={t("zoneNewTask")}
            aria-label={t("zoneNewTask")}
            onPointerDown={(event) => event.stopPropagation()}
            onClick={(event) => {
              event.stopPropagation();
              data.onNewTask?.();
            }}
          >
            <Plus className="h-3.5 w-3.5" />
          </button>
        )}
      </div>
    </div>
  );
}

export const ZoneNode = memo(ZoneNodeImpl);
