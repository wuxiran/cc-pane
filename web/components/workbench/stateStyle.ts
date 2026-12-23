/**
 * 工作台状态 → 颜色（docs/46 §3：结果态用 status-*，进行中用 accent，搁置是中性事实）。
 * 「需要你」一律琥珀，且卡片上同时写出种类文字（形状/文字冗余，不只靠颜色）。
 */
import type { TFunction } from "i18next";
import type { NeedsYouKind, TaskThread, WorkbenchState } from "@/types/workbench";
import { minutesSince } from "@/lib/workbench/threads";

export function stateColor(state: WorkbenchState, kind?: NeedsYouKind | null): string {
  switch (state) {
    case "needs_you":
      return kind === "error" ? "var(--app-status-danger)" : "var(--app-status-warning)";
    case "running":
      return "var(--app-accent)";
    case "done":
      return "var(--app-status-success)";
    default:
      return "var(--app-text-tertiary)";
  }
}

export function stateBackground(state: WorkbenchState, kind?: NeedsYouKind | null): string {
  switch (state) {
    case "needs_you":
      return kind === "error" ? "var(--app-status-danger-bg)" : "var(--app-status-warning-bg)";
    case "running":
      return "color-mix(in srgb, var(--app-accent) 14%, transparent)";
    case "done":
      return "var(--app-status-success-bg)";
    default:
      return "var(--app-hover)";
  }
}

/** 画布搜索命中的彩色框：不和任何状态色（琥珀 / 红 / 绿 / accent）撞色 */
export const SEARCH_HIT_COLOR = "var(--app-tag-pink)";

export const PARENT_EDGE_COLOR = "var(--app-text-tertiary)";
export const FOLLOWS_EDGE_COLOR = "var(--app-tag-purple)";
export const WORKER_EDGE_COLOR = "var(--app-tag-cyan)";
export const FLOW_EDGE_COLOR = "var(--app-tag-blue)";
export const RELATED_EDGE_COLOR = "var(--app-tag-amber)";
export const DETERMINISTIC_SPLIT_COLOR = "var(--app-tag-cyan)";
export const MODEL_SPLIT_COLOR = "var(--app-tag-purple)";

/** 卡片 / 列表上的状态短标签：需要你时写种类（等回复 / 等授权 / 报错 / 待验收）。 */
export function stateLabel(t: TFunction<"workbench">, thread: TaskThread): string {
  if (thread.state === "needs_you" && thread.needsYou) return t(`needs.${thread.needsYou.kind}`);
  return t(`states.${thread.state}`);
}

/** 「已等 N 分钟 / N 小时」。 */
export function waitedLabel(t: TFunction<"workbench">, since: string | null | undefined, now: number): string | null {
  const minutes = minutesSince(since, now);
  if (minutes === null) return null;
  if (minutes < 1) return t("waitedJustNow");
  if (minutes < 120) return t("waitedMinutes", { count: minutes });
  return t("waitedHours", { count: Math.floor(minutes / 60) });
}

/** 在等你什么：摘要里的具体问题，没有就按种类给通用文案。 */
export function needsYouText(t: TFunction<"workbench">, thread: TaskThread, titles?: ReadonlyMap<string, string>): string | null {
  const need = thread.needsYou;
  if (!need) return null;
  if (need.fromChild) {
    return t("fromChild", { title: titles?.get(need.fromChild) ?? need.fromChild });
  }
  return need.question.trim() || t(`needsFallback.${need.kind}`);
}
