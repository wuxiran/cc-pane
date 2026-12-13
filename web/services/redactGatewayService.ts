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

/**
 * 会话的网关路由状态（镜像 cc-panes-core RedactionRouteStatus）。
 * `unknown` = 答不了（web 端、旧 daemon、读取失败、远程设备会话），**不等于**未路由。
 */
export type RedactionRouteStatus =
  | { status: "routed"; stats: RedactionStats }
  | { status: "notRouted" }
  | { status: "unknown" };

const UNKNOWN: RedactionRouteStatus = { status: "unknown" };

function isRouteStatus(value: unknown): value is RedactionRouteStatus {
  if (!value || typeof value !== "object") return false;
  const status = (value as { status?: unknown }).status;
  if (status === "routed") return typeof (value as { stats?: unknown }).stats === "object";
  return status === "notRouted" || status === "unknown";
}

export const redactGatewayService = {
  /** 读取失败、非桌面端或返回形状不认识时一律 `unknown`。 */
  async getSessionRouteStatus(sessionId: string): Promise<RedactionRouteStatus> {
    try {
      const result = await invokeIfTauri<unknown>("get_terminal_redaction_stats", { sessionId });
      return isRouteStatus(result) ? result : UNKNOWN;
    } catch {
      return UNKNOWN;
    }
  },
};
