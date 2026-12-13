import { useEffect, useState } from "react";
import { redactGatewayService, type RedactionStats } from "@/services/redactGatewayService";

/** 轮询间隔：计数只是低调提示，不需要实时。 */
export const REDACTION_STATS_POLL_MS = 15_000;

function pageHidden(): boolean {
  return typeof document !== "undefined" && document.visibilityState === "hidden";
}

export interface RedactionStatsState {
  stats: RedactionStats | null;
  /** 当前 sessionId 至少读到过一次结果（null 也算）；用来区分「还没读到」和「没走网关」。 */
  loaded: boolean;
}

/** 跟踪会话的脱敏统计。`sessionId` 为 null（开关关 / 不可能走网关）时不发请求、返回 null。 */
export function useRedactionStats(sessionId: string | null, enabled: boolean): RedactionStats | null {
  return useRedactionStatsState(sessionId, enabled).stats;
}

/** 同 `useRedactionStats`，额外给出是否已读到过结果。 */
export function useRedactionStatsState(sessionId: string | null, enabled: boolean): RedactionStatsState {
  const [state, setState] = useState<RedactionStatsState>({ stats: null, loaded: false });

  useEffect(() => {
    setState({ stats: null, loaded: false });
    if (!enabled || !sessionId) return;
    let cancelled = false;
    const tick = async () => {
      if (pageHidden()) return;
      const next = await redactGatewayService.getSessionStats(sessionId);
      if (!cancelled) setState({ stats: next, loaded: true });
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
