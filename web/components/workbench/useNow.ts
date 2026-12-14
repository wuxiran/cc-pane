import { useEffect, useState } from "react";

/** 每隔 `intervalMs` 刷新一次的当前时间（「已等 N 分钟」「N 天没动」用）。 */
export function useNow(intervalMs = 30_000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(timer);
  }, [intervalMs]);
  return now;
}
