// 「凭设备令牌连进本机的客户端」列表：设置 → Web 访问 → 其他设备 与 侧栏「设备」视图共用。
// 两处任一处发现令牌集合变了（配对成功、吊销、撤销其他全部），广播一次，另一处立即重读；
// 切回窗口时也重读（设置可能开在独立窗口里，窗口事件跨不过去）。
import { useCallback, useEffect, useRef, useState } from "react";
import { listDeviceAccess, type DeviceAccessRecord } from "@/services/deviceService";
import { getErrorMessage } from "@/utils";

export const DEVICE_ACCESS_CHANGED_EVENT = "ccpanes:device-access-changed";

/** 只比身份与状态，活跃时间每分钟都在变，不算「令牌变了」。 */
function signatureOf(records: DeviceAccessRecord[]): string {
  return records
    .map((record) => `${record.id}:${record.name}:${record.expired ? 1 : 0}`)
    .sort()
    .join("|");
}

interface Options {
  /** 定时重读间隔；不传 = 不定时（调用方自己驱动） */
  pollMs?: number;
}

export function useDeviceAccessList({ pollMs }: Options = {}) {
  const [records, setRecords] = useState<DeviceAccessRecord[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const signatureRef = useRef<string | null>(null);

  const reload = useCallback(async () => {
    try {
      const next = (await listDeviceAccess()) ?? [];
      const signature = signatureOf(next);
      const previous = signatureRef.current;
      signatureRef.current = signature;
      setRecords(next);
      setError(null);
      setNow(Date.now());
      if (previous !== null && previous !== signature) {
        window.dispatchEvent(new Event(DEVICE_ACCESS_CHANGED_EVENT));
      }
    } catch (reason) {
      setError(getErrorMessage(reason));
    }
  }, []);

  useEffect(() => {
    void reload();
    const onChanged = () => void reload();
    window.addEventListener(DEVICE_ACCESS_CHANGED_EVENT, onChanged);
    window.addEventListener("focus", onChanged);
    return () => {
      window.removeEventListener(DEVICE_ACCESS_CHANGED_EVENT, onChanged);
      window.removeEventListener("focus", onChanged);
    };
  }, [reload]);

  useEffect(() => {
    if (!pollMs) return;
    const timer = window.setInterval(() => void reload(), pollMs);
    return () => window.clearInterval(timer);
  }, [pollMs, reload]);

  return { records, error, now, reload };
}
