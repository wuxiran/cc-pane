import { useEffect, useState } from "react";
import { redactGatewayService, type RedactionRouteStatus, type RedactionStats } from "@/services/redactGatewayService";

/** 轮询间隔：计数只是低调提示，不需要实时。 */
export const REDACTION_STATS_POLL_MS = 15_000;

function pageHidden(): boolean {
  return typeof document !== "undefined" && document.visibilityState === "hidden";
}

/** `pending` = 还没读到过结果；其余同后端三态。 */
export type RedactionRoute = "pending" | RedactionRouteStatus["status"];

export interface RedactionStatsState {
  /** 走网关时的统计；其他状态为 null。 */
  stats: RedactionStats | null;
  route: RedactionRoute;
}

/** 跟踪会话的网关路由状态与统计。`sessionId` 为 null（开关关 / 不可能走网关）时不发请求。 */
export function useRedactionStatsState(sessionId: string | null, enabled: boolean): RedactionStatsState {
  const [state, setState] = useState<RedactionStatsState>({ stats: null, route: "pending" });

  useEffect(() => {
    setState({ stats: null, route: "pending" });
    if (!enabled || !sessionId) return;
    let cancelled = false;
    const tick = async () => {
      if (pageHidden()) return;
      const next = await redactGatewayService.getSessionRouteStatus(sessionId);
      if (cancelled) return;
      setState(next.status === "routed" ? { stats: next.stats, route: "routed" } : { stats: null, route: next.status });
    };
    void tick();
    const timer = setInterval(() => void tick(), REDACTION_STATS_POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [enabled, sessionId]);

  return state;
}
