import type { UsageActivityResult, UsageQueryResult } from "@/types/usageStats";
import type { ContextUsageSnapshot } from "@/types/contextUsage";
import type { SessionCostSnapshot } from "@/types/sessionCost";
import { apiGet, apiJson, invokeOrApi } from "./apiClient";

export const usageStatsService = {
  async queryContextUsage(ptySessionId: string): Promise<ContextUsageSnapshot> {
    return invokeOrApi<ContextUsageSnapshot>(
      "query_context_usage",
      { ptySessionId },
      () => apiGet<ContextUsageSnapshot>(`/api/context-usage/${encodeURIComponent(ptySessionId)}`),
    );
  },

  async querySessionCost(ptySessionId: string): Promise<SessionCostSnapshot> {
    return invokeOrApi<SessionCostSnapshot>(
      "query_session_cost",
      { ptySessionId },
      () => apiGet<SessionCostSnapshot>(`/api/session-cost/${encodeURIComponent(ptySessionId)}`),
    );
  },

  async queryUsage(
    rangeDays: number,
    workspaceFilter?: string | null,
  ): Promise<UsageQueryResult> {
    const args = { rangeDays, workspaceFilter: workspaceFilter || null };
    return invokeOrApi<UsageQueryResult>("query_usage_stats", args, () =>
      apiGet<UsageQueryResult>("/api/usage-stats", args),
    );
  },

  /** 首页活跃度面板：默认 371 天（53 周热力图）+ 最近 30 天的模型趋势。 */
  async queryActivity(
    rangeDays = 371,
    modelDays = 30,
    workspaceFilter?: string | null,
  ): Promise<UsageActivityResult> {
    const args = { rangeDays, modelDays, workspaceFilter: workspaceFilter || null };
    return invokeOrApi<UsageActivityResult>("query_usage_activity", args, () =>
      apiGet<UsageActivityResult>("/api/usage-stats/activity", args),
    );
  },

  async refreshUsage(): Promise<void> {
    return invokeOrApi<void>("refresh_usage_stats", undefined, () =>
      apiJson<void>("/api/usage-stats/refresh", "POST"),
    );
  },

  async recordInputChars(sessionId: string, charCount: number): Promise<void> {
    if (charCount <= 0) return;
    return invokeOrApi<void>("record_terminal_input", { sessionId, charCount }, () =>
      apiJson<void>("/api/usage-stats/input", "POST", { sessionId, charCount }),
    );
  },
};
