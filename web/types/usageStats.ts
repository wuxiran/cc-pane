export interface UsageTotals {
  charCount: number;
  tokenInput: number;
  tokenOutput: number;
  tokenCacheRead: number;
  tokenCacheCreation: number;
}

export interface UsageDayPoint {
  date: string;
  byCli?: Record<string, UsageTotals>;
  claudeChars: number;
  codexChars: number;
  unknownChars: number;
  claudeTokensIn: number;
  claudeTokensOut: number;
  claudeCacheRead: number;
  claudeCacheCreation: number;
  codexTokensIn: number;
  codexTokensOut: number;
  codexCacheRead: number;
  codexCacheCreation: number;
}

export interface UsageQueryResult {
  series: UsageDayPoint[];
  totals: UsageTotals;
  byCli: Record<string, UsageTotals>;
  workspaces: string[];
}

/** 首页活跃度面板：单日 token 合计与用户提问数（「轮消息」）。 */
export interface UsageActivityDay {
  date: string;
  tokens: number;
  turns: number;
}

export interface UsageModelDayPoint {
  date: string;
  model: string;
  tokens: number;
}

export interface UsageLongestSession {
  cliTool: string;
  startedAtMs: number;
  endedAtMs: number;
  durationMs: number;
}

export interface UsageActivityResult {
  /** 连续日期（升序，含今天）。 */
  days: UsageActivityDay[];
  /** 最近 modelDays 天的日 × 模型 token（稀疏）。 */
  models: UsageModelDayPoint[];
  sessionCount: number;
  longestSession: UsageLongestSession | null;
  workspaces: string[];
}
