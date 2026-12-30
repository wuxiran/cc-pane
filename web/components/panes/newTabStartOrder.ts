// 新标签页「开始」按钮的排序：按真实使用频率，最常用的排前面。
//
// 口径：
// - 统计窗口：最近 30 天。
// - CLI / 终端：启动历史（launch_history）里每条记录算一次启动，终端是 cliTool = "none"；
//   cliTool 为空的旧记录说不清是哪个，不计。
// - 全局计数为主（单个项目的数据太稀疏），本项目计数只用来打破平局；
//   再平局（含完全没历史）就保持传入的默认顺序。
// 排序只依赖「按钮 id 列表 + 计数」，不写死具体 CLI，新加的启动项自动参与。
import { useEffect, useMemo, useState } from "react";
import { historyService, type LaunchRecord } from "@/services";
import { samePath } from "@/components/agentchat/chatPaths";

/** 终端按钮的 id，与启动历史里纯终端的 cliTool 一致。 */
export const NEW_TAB_TERMINAL_ITEM = "none";
export const NEW_TAB_USAGE_WINDOW_MS = 30 * 24 * 60 * 60 * 1000;
/** 拉多少条启动历史来统计（按时间倒序，30 天内一般够用）。 */
const USAGE_HISTORY_LIMIT = 500;

export interface LaunchUsage {
  global: Record<string, number>;
  project: Record<string, number>;
}

const EMPTY_USAGE: LaunchUsage = { global: {}, project: {} };

function bump(counts: Record<string, number>, id: string) {
  counts[id] = (counts[id] ?? 0) + 1;
}

function parseTime(value: string): number {
  const time = Date.parse(value);
  return Number.isNaN(time) ? 0 : time;
}

/** 统计窗口内每个启动项的使用次数（全局 + 本项目）。 */
export function countLaunchUsage(
  records: readonly Pick<LaunchRecord, "cliTool" | "launchedAt" | "projectPath">[],
  projectPath: string,
  now: number,
  windowMs = NEW_TAB_USAGE_WINDOW_MS,
): LaunchUsage {
  const since = now - windowMs;
  const usage: LaunchUsage = { global: {}, project: {} };
  const inProject = (path: string | undefined) => !!projectPath && !!path && samePath(path, projectPath);
  for (const record of records) {
    const id = record.cliTool?.trim().toLowerCase();
    if (!id || parseTime(record.launchedAt) < since) continue;
    bump(usage.global, id);
    if (inProject(record.projectPath)) bump(usage.project, id);
  }
  return usage;
}

/** 按使用次数排序：全局次数降序 → 本项目次数降序 → 原默认顺序。不改动入参。 */
export function orderByUsage<T extends string>(ids: readonly T[], usage: LaunchUsage): T[] {
  const index = new Map(ids.map((id, i) => [id, i]));
  return [...ids].sort((a, b) =>
    (usage.global[b] ?? 0) - (usage.global[a] ?? 0)
    || (usage.project[b] ?? 0) - (usage.project[a] ?? 0)
    || index.get(a)! - index.get(b)!);
}

// 上一次拉到的原始数据：下一个新标签页直接用它出首屏顺序，避免数据到达后按钮跳位。
let cachedRecords: LaunchRecord[] | null = null;

/** 测试用：清掉模块级缓存。 */
export function resetLaunchUsageCacheForTests() {
  cachedRecords = null;
}

async function loadUsageRecords(): Promise<LaunchRecord[]> {
  try {
    return (await historyService.list(USAGE_HISTORY_LIMIT)) ?? [];
  } catch {
    return [];
  }
}

const usageOf = (records: LaunchRecord[], projectPath: string) =>
  countLaunchUsage(records, projectPath, Date.now());

/**
 * 页面挂载时定一次使用次数，之后不再变，按钮不会在页面打开期间跳来跳去。
 * 有上次的缓存就直接用（后台刷新缓存给下一个页面）；没有缓存时等数据到了排一次。
 */
export function useNewTabLaunchUsage(projectPath: string): LaunchUsage {
  const [usage, setUsage] = useState<LaunchUsage>(() => (cachedRecords ? usageOf(cachedRecords, projectPath) : EMPTY_USAGE));
  const [hadCache] = useState(() => cachedRecords !== null);
  useEffect(() => {
    let cancelled = false;
    void loadUsageRecords().then((records) => {
      cachedRecords = records;
      if (!cancelled && !hadCache) setUsage(usageOf(records, projectPath));
    });
    return () => { cancelled = true; };
  }, [hadCache, projectPath]);
  return usage;
}

/** 用冻结的计数给启动项排序；id 列表变化（如 CLI 探测完成）时按同一份计数重排。 */
export function useUsageOrderedItems<T extends string>(ids: readonly T[], usage: LaunchUsage): T[] {
  return useMemo(() => orderByUsage(ids, usage), [ids, usage]);
}
