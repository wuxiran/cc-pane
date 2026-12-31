import type { TFunction } from "i18next";
import { useTabAttentionStore } from "@/stores/useTabAttentionStore";
import { useTabResourceBadgeStore } from "@/stores/useTabResourceBadgeStore";
import { useResourcePopoverStore } from "@/stores/useResourcePopoverStore";
import TabScheduleIndicator from "@/components/tabSchedules/TabScheduleIndicator";
import { formatSize } from "@/utils";

interface TabBadgeDotsProps {
  tabId: string;
  t: TFunction<"panes">;
}

/**
 * 标签右侧的小标记，各自只订阅自己的条目，避免任何标记变化全列表重渲：
 * - 红点：注意标记（完成 / 出错 / 等输入）；出错和等输入切过去即灭，完成要显式「已查看」才灭（docs/78）；
 * - 琥珀点：正在吃资源（docs/107 W4），**不随可见清除**，条件消失才灭；
 *   点一下打开资源管理器并定位到该会话；
 * - 时钟：标签上有还会触发的定时（docs/127），点开定时任务弹窗。
 */
export default function TabBadgeDots({ tabId, t }: TabBadgeDotsProps) {
  const hasAttentionMark = useTabAttentionStore((st) => Boolean(st.entries[tabId]));
  const resource = useTabResourceBadgeStore((st) => st.entries[tabId]);
  const openForSession = useResourcePopoverStore((st) => st.openForSession);

  return (
    <>
      <TabScheduleIndicator tabId={tabId} />
      {hasAttentionMark && (
        <span
          aria-label={t("tabAttentionDot")}
          className="h-1.5 w-1.5 shrink-0 rounded-full"
          style={{ background: "var(--app-status-danger)" }}
        />
      )}
      {resource && resource.reason === "queued" && (
        // 排队 chip（docs/107 W8）：位次是用户要看的数字，光一个点不够
        <span
          aria-label={queueChipLabel(resource.queuePosition, resource.queueTotal, t)}
          className="shrink-0 rounded px-1 text-[length:var(--text-micro)] leading-4"
          style={{
            background: "color-mix(in srgb, var(--app-status-warning) 18%, transparent)",
            color: "var(--app-status-warning)",
          }}
        >
          {queueChipLabel(resource.queuePosition, resource.queueTotal, t)}
        </span>
      )}
      {resource && resource.reason !== "queued" && (
        <button
          type="button"
          aria-label={t("tabResourceDot")}
          title={resourceTitle(resource.cpuPercent, resource.memoryBytes, t)}
          className="flex h-3 w-3 shrink-0 items-center justify-center rounded-full hover:bg-[var(--app-hover)]"
          onPointerDown={(e) => e.stopPropagation()}
          onClick={(e) => {
            e.stopPropagation();
            if (resource.sessionId) openForSession(resource.sessionId);
            else useResourcePopoverStore.getState().setOpen(true);
          }}
        >
          <span
            className="h-1.5 w-1.5 rounded-full"
            style={{ background: "var(--app-status-warning)" }}
          />
        </button>
      )}
    </>
  );
}

function queueChipLabel(
  position: number | undefined,
  total: number | undefined,
  t: TFunction<"panes">,
): string {
  return t("tabQueueChip", { position: position ?? 0, total: total ?? 0 });
}

function resourceTitle(
  cpuPercent: number | undefined,
  memoryBytes: number | undefined,
  t: TFunction<"panes">,
): string {
  const parts: string[] = [];
  if (cpuPercent !== undefined) parts.push(`CPU ${Math.round(cpuPercent)}%`);
  if (memoryBytes !== undefined) parts.push(formatSize(memoryBytes));
  return parts.length > 0 ? `${t("tabResourceDot")} · ${parts.join(" · ")}` : t("tabResourceDot");
}
