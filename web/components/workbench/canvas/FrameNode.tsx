import { memo, useState } from "react";
import { NodeResizer, type Node, type NodeProps } from "@xyflow/react";
import { useTranslation } from "react-i18next";
import { Link2 } from "lucide-react";
import InlineRename from "@/components/ui/InlineRename";
import { MIN_ZONE_H, MIN_ZONE_W } from "@/lib/workbench/canvasBook";
import { SEARCH_HIT_COLOR } from "../stateStyle";

export interface FrameData extends Record<string, unknown> {
  zoneId: string;
  name: string;
  /** 绑定在这个框里的卡数 */
  bound: number;
  far: boolean;
  /** 刚建出来（⌘G / 新建区域框）：标题直接进入编辑 */
  editing: boolean;
  /** 正在拖的卡放下会绑到这里 */
  dropTarget: boolean;
  /** 搜索命中这个框名：彩色实线框 */
  searchHit?: boolean;
  onRename: (zoneId: string, name: string) => void;
  onEditDone: () => void;
  onResizeStart: () => void;
  onResizeEnd: () => void;
}

export type FrameNodeType = Node<FrameData, "frame">;

/** 手动区域框（docs/118「绑定：区域框和卡片成为一组」）：拖标题整组移动，边角可拉伸，双击标题改名。 */
function FrameNodeImpl({ data, width, height }: NodeProps<FrameNodeType>) {
  const { t } = useTranslation("workbench");
  const [draft, setDraft] = useState<string | null>(null);
  const editing = draft !== null || data.editing;
  const value = draft ?? data.name;
  const finish = (commit: boolean) => {
    if (commit) data.onRename(data.zoneId, value);
    setDraft(null);
    data.onEditDone();
  };
  return (
    <div
      data-testid="workbench-frame"
      data-zone-id={data.zoneId}
      data-drop-target={data.dropTarget ? "true" : undefined}
      data-search-hit={data.searchHit || undefined}
      className={`pointer-events-none relative rounded-xl border-2 ${data.searchHit ? "border-solid" : "border-dashed border-[var(--app-accent)]"}`}
      style={{
        width,
        height,
        background: `color-mix(in srgb, ${data.searchHit ? SEARCH_HIT_COLOR : "var(--app-accent)"} ${data.searchHit ? 8 : 5}%, transparent)`,
        borderColor: data.searchHit ? SEARCH_HIT_COLOR : undefined,
      }}
    >
      <NodeResizer
        minWidth={MIN_ZONE_W}
        minHeight={MIN_ZONE_H}
        lineClassName="workbench-frame-resize-line"
        handleClassName="workbench-frame-resize-handle"
        onResizeStart={data.onResizeStart}
        onResizeEnd={data.onResizeEnd}
      />
      <div className="workbench-zone-handle pointer-events-auto absolute left-0 right-0 top-0 flex h-[30px] cursor-grab items-center gap-2 px-3 active:cursor-grabbing">
        {editing ? (
          <InlineRename
            value={value}
            onChange={setDraft}
            onConfirm={() => finish(true)}
            onCancel={() => finish(false)}
            className="nodrag h-6 w-48 rounded border border-[var(--app-accent)] bg-[var(--app-panel-bg)] px-1.5 text-[length:var(--text-small)] text-[var(--app-text-primary)] outline-none"
          />
        ) : (
          <span
            className="truncate font-semibold text-[var(--app-accent)]"
            style={{ fontSize: data.far ? "var(--text-display)" : "var(--text-small)" }}
            onDoubleClick={() => setDraft(data.name)}
          >
            {data.name || t("zones.untitled")}
          </span>
        )}
        <span
          className="inline-flex items-center gap-0.5 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]"
          aria-label={t("zones.boundCount", { count: data.bound })}
        >
          <Link2 className="size-3" aria-hidden="true" />
          {data.bound}
        </span>
      </div>
    </div>
  );
}

export const FrameNode = memo(FrameNodeImpl);
