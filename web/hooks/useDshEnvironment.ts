import { useCallback, useEffect, useState } from "react";
import { dshService, type DshEnvironmentInfo } from "@/services/dshService";
import { isTauriRuntime } from "@/services/runtime";

// 一次会话内共享同一个探测结果：探测要解析 Node 与 dsh，不便宜，
// 新标签页、设置页、启动询问都要用。刷新（关联/拒绝之后）时整体替换。
let cached: Promise<DshEnvironmentInfo | null> | null = null;
const listeners = new Set<(info: DshEnvironmentInfo | null) => void>();

function load(force = false): Promise<DshEnvironmentInfo | null> {
  if (!isTauriRuntime()) return Promise.resolve(null);
  if (!cached || force) {
    // 包一层 Promise：被 mock 掉的 invoke 可能同步返回 undefined。
    cached = Promise.resolve()
      .then(() => dshService.getEnvironment())
      .then((info) => (info && typeof info === "object" ? info : null))
      .catch(() => null);
    void cached.then((info) => listeners.forEach((listener) => listener(info)));
  }
  return cached;
}

/** dsh 可用性与用户环境关联状态（会话内缓存，`refresh` 强制重读）。 */
export function useDshEnvironment(): {
  info: DshEnvironmentInfo | null;
  refresh: () => Promise<DshEnvironmentInfo | null>;
} {
  const [info, setInfo] = useState<DshEnvironmentInfo | null>(null);
  useEffect(() => {
    let alive = true;
    const listener = (next: DshEnvironmentInfo | null) => { if (alive) setInfo(next); };
    listeners.add(listener);
    void load().then(listener);
    return () => { alive = false; listeners.delete(listener); };
  }, []);
  const refresh = useCallback(() => load(true), []);
  return { info, refresh };
}

/** 测试用：清掉会话缓存。 */
export function resetDshEnvironmentCache(): void {
  cached = null;
}
