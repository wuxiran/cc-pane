// 脱敏网关（docs/117）的会话统计：只有计数，不含原文。桌面端专用，web 端没有这条命令。
import { invokeIfTauri } from "./runtime";

/** 一个会话的脱敏统计（镜像 cc-panes-core RedactionStats）。 */
export interface RedactionStats {
  /** 不同密钥的个数。 */
  distinct: number;
  /** 按种类的不同密钥个数（kind 是规则名，如 anthropic_key）。 */
  byKind: Record<string, number>;
  /** 累计替换次数（每次请求都带完整历史，会远大于 distinct）。 */
  replacements: number;
  /** 经网关的请求数。 */
  requests: number;
  /** 格式无法识别、原样转发的请求数。 */
  passthrough: number;
}

export const redactGatewayService = {
  /** 会话不经网关（或旧 daemon 没这条路由、或读取失败）时返回 null。 */
  async getSessionStats(sessionId: string): Promise<RedactionStats | null> {
    try {
      return (await invokeIfTauri<RedactionStats | null>("get_terminal_redaction_stats", { sessionId })) ?? null;
    } catch {
      return null;
    }
  },
};
