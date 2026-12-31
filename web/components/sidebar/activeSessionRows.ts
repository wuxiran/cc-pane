// 会话视图「活跃」分区的数据派生：全部普通布局里有活 PTY 的终端标签（不只当前布局）。
// 复用 collectTerminalRows（工作空间树 / 任务面板同一口径），这里只补「在哪个布局」。
import { isBusyStatus } from "@/types";
import type { TerminalStatusInfo } from "@/types";
import { eachLayoutTree } from "@/stores/paneLayoutHelpers";
import type { PanesState } from "@/stores/panesStoreTypes";
import { collectTerminalRows, type PanesLayoutSlice } from "./workspaceTerminals";

export interface ActiveSessionRow {
  tabId: string;
  layoutId: string;
  /** 不在当前布局时的布局名（行上显示）；当前布局为 null */
  layoutName: string | null;
  title: string;
  busy: boolean;
}

/** 当前布局的行在前，其余按布局序；布局内保持标签顺序（不按状态重排，轮询下重排会让点击落空）。 */
export function selectActiveSessionRows(
  state: PanesLayoutSlice,
  statusMap: Map<string, TerminalStatusInfo>,
): ActiveSessionRow[] {
  const layoutNames = new Map<string, string>();
  eachLayoutTree(state as PanesState, (layout) => layoutNames.set(layout.id, layout.name));
  const rows = collectTerminalRows(state, [], statusMap).map((row) => ({
    tabId: row.tabId,
    layoutId: row.layoutId,
    layoutName: row.layoutId === state.currentLayoutId ? null : layoutNames.get(row.layoutId) ?? "",
    title: row.title,
    busy: row.status !== null && isBusyStatus(row.status),
  }));
  return [
    ...rows.filter((row) => row.layoutId === state.currentLayoutId),
    ...rows.filter((row) => row.layoutId !== state.currentLayoutId),
  ];
}
