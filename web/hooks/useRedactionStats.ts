import { useEffect, useState } from "react";
import { redactGatewayService, type RedactionStats } from "@/services/redactGatewayService";

/** 轮询间隔：计数只是低调提示，不需要实时。 */
export const REDACTION_STATS_POLL_MS = 15_000;

function pageHidden(): boolean {
  return typeof document !== "undefined" && document.visibilityState === "hidden";
}

/** 跟踪会话的脱敏统计。`sessionId` 为 null（开关关 / 不可能走网关）时不发请求、返回 null。 */
export function useRedactionStats(sessionId: string | null, enabled: boolean): RedactionStats | null {
  const [stats, setStats] = useState<RedactionStats | null>(null);

  useEffect(() => {
    setStats(null);
    if (!enabled || !sessionId) return;
    let cancelled = false;
    const tick = async () => {
      if (pageHidden()) return;
      const next = await redactGatewayService.getSessionStats(sessionId);
      if (!cancelled) setStats(next);
    };
    void tick();
    const timer = setInterval(() => void tick(), REDACTION_STATS_POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [enabled, sessionId]);

  return stats;
}
