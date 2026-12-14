import { memo } from "react";
import type { Node, NodeProps } from "@xyflow/react";
import { useTranslation } from "react-i18next";

export interface ZoneData extends Record<string, unknown> {
  label: string;
  count: number;
  far: boolean;
}

export type ZoneNodeType = Node<ZoneData, "zone">;

/** 工作空间区域：虚线外框 + 标题栏（拖标题栏整体移动区域内的卡）。 */
function ZoneNodeImpl({ data, width, height }: NodeProps<ZoneNodeType>) {
  const { t } = useTranslation("workbench");
  return (
    <div
      data-testid="workbench-zone"
      className="pointer-events-none relative rounded-xl border border-dashed border-[var(--app-border)]"
      style={{ width, height, background: "color-mix(in srgb, var(--app-hover) 40%, transparent)" }}
    >
      <div className="workbench-zone-handle pointer-events-auto absolute left-0 right-0 top-0 flex h-[30px] cursor-grab items-center gap-2 px-3 active:cursor-grabbing">
        <span className="rounded border border-[var(--app-border)] px-1 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
          {t("zoneTag")}
        </span>
        <span
          className="truncate font-semibold text-[var(--app-text-secondary)]"
          style={{ fontSize: data.far ? "var(--text-display)" : "var(--text-small)" }}
        >
          {data.label}
        </span>
        <span className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{data.count}</span>
      </div>
    </div>
  );
}

export const ZoneNode = memo(ZoneNodeImpl);
