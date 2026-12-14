import { useEffect, useMemo, useRef, useState } from "react";
import { useActivityBarStore, usePanesStore } from "@/stores";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import { focusedSessionId, seenReportKey } from "@/lib/workbench/seen";
import { markSeen } from "./workbenchActions";
import { useAutoSplitNotice } from "./AutoSplitNotice";

function useWindowAttended(): boolean {
  const read = () =>
    typeof document === "undefined" || (document.visibilityState === "visible" && document.hasFocus());
  const [attended, setAttended] = useState(read);
  useEffect(() => {
    const update = () => setAttended(read());
    window.addEventListener("focus", update);
    window.addEventListener("blur", update);
    document.addEventListener("visibilitychange", update);
    return () => {
      window.removeEventListener("focus", update);
      window.removeEventListener("blur", update);
      document.removeEventListener("visibilitychange", update);
    };
  }, []);
  return attended;
}

/**
 * 工作台常驻后台（不渲染任何东西）：
 * - 订阅任务表（侧栏「需要你」和活动栏徽标在任何视图下都要是新的）
 * - 用户把某会话的窗格放在前台 = 看过，清掉它的「待验收」
 * - 会话被自动切到新任务时，底部提示一次（docs/118 §7.8）
 */
export default function WorkbenchBackground() {
  const init = useWorkbenchStore((s) => s.init);
  const threads = useWorkbenchStore((s) => s.threads);
  const appViewMode = useActivityBarStore((s) => s.appViewMode);
  const rootPane = usePanesStore((s) => s.rootPane);
  const activePaneId = usePanesStore((s) => s.activePaneId);
  const attended = useWindowAttended();
  const reported = useRef<string | null>(null);

  useEffect(() => init(), [init]);
  useAutoSplitNotice();

  const sessionId = useMemo(
    () => (appViewMode === "panes" || appViewMode === "orchestration" ? focusedSessionId(rootPane, activePaneId) : null),
    [appViewMode, rootPane, activePaneId],
  );

  useEffect(() => {
    if (!attended || !sessionId) return;
    const key = seenReportKey(threads, sessionId);
    if (!key || key === reported.current) return;
    reported.current = key;
    markSeen(sessionId);
  }, [attended, sessionId, threads]);

  return null;
}
