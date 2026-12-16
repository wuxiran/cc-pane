// 前端 hidden 会话上报（docs/78）。
//
// 链路：本 hook 订阅可见性聚合 → Tauri command → app 侧 control link →
// daemon 按连接把这些会话的输出在**源头**断流（delta 照常累积，unhide 走
// desync 快照重建）。
//
// **上报不保证生效**：旧 daemon 静默丢弃、断线期间无投递、web 直连模式没有
// control 通道。前端 512KB 积压是永久兜底，不因上报而放松——这条写进了
// docs/78 与 CLAUDE.md。
import { useEffect } from "react";
import { usePanesStore } from "@/stores";
import { useTabViewStateStore, type ViewAggregate } from "@/stores/useTabViewStateStore";
import { collectTabs, collectTerminalLeaves, collectTerminalSessionIdsWithSaved } from "@/lib/paneSessions";
import { findSessionPointer } from "@/stores/panes/sessionReferences";
import { useSessionOwnershipStore } from "@/stores/useSessionOwnershipStore";
import { invokeIfTauri, isTauriRuntime } from "@/services/runtime";
import { setHiddenTerminalOutputSessions } from "@/services/terminalService";
import { handleErrorSilent } from "@/utils/errorHandler";
import type { LayoutEntry, PaneNode, TerminalPaneLeaf } from "@/types";

// Keep the source-side gate close to the visibility edge. A long debounce lets a
// newly hidden pane flood the renderer before the daemon stops that stream.
const REPORT_DEBOUNCE_MS = 100;

/**
 * 从聚合表 + 布局树推导「当前不可见的会话全集」。纯函数，便于测试。
 *
 * 口径规则：
 * 1. tab 隐藏 = 有聚合记录且 anyVisible=false（forceAllHidden 时：全部 tab）；
 *    从未上报过的 tab 走安全默认（视为可见），宁可多推流也不错杀；
 * 2. **弹出标签永远视为可见**：弹窗在独立 WebView、独立 store，它的视图上报主窗口
 *    看不见；daemon 掐的是整个 app 连接（Rust 桥被两个 WebView 共用），判成隐藏
 *    = 弹窗里正在看的终端冻结；
 * 3. 会话取自树（含 savedSessionId，与销毁口径一致），并且**会话级**判定：只有在
 *    没有任何可见的真实视图引用它时才算隐藏。同一 PTY 被两个 tab 引用时（事故
 *    770cae85），隐藏的那个曾把会话报成 hidden，可见那个一帧都收不到。指针视图
 *    （isPointerLeaf，归属规则下不挂 TerminalView 的格子）和被阻断 / 启动失败的格子
 *    （只显示阻断面板，同样不挂 TerminalView）都不算真实视图；
 * 4. selfchat: 前缀的 owner 不在 pane 树里，本上报不覆盖。
 */
/** 被阻断 / 启动失败的格子只渲染阻断面板，不挂 TerminalView、不消费输出。 */
function rendersTerminal(leaf: TerminalPaneLeaf): boolean {
  return !leaf.restoreBlockedReason && !leaf.launchError;
}

export function deriveHiddenSessions(
  aggregate: Record<string, ViewAggregate>,
  layouts: Array<Pick<LayoutEntry, "id" | "rootPane">>,
  currentLayoutId: string,
  currentRootPane: PaneNode,
  isPoppedOut: (tabId: string) => boolean,
  forceAllHidden = false,
  isPointerLeaf: (layoutId: string, tabId: string, leaf: TerminalPaneLeaf) => boolean = () => false,
): string[] {
  const isTabHidden = (tabId: string): boolean => {
    if (isPoppedOut(tabId)) return false;
    if (forceAllHidden) return true;
    const agg = aggregate[tabId];
    return Boolean(agg && !agg.anyVisible);
  };
  const sessions = new Set<string>();
  const visibleSessions = new Set<string>();
  for (const layout of layouts) {
    const tree = layout.id === currentLayoutId ? currentRootPane : layout.rootPane;
    if (!tree) continue;
    for (const tab of collectTabs(tree)) {
      const hidden = isTabHidden(tab.id);
      if (tab.contentType !== "terminal" || !tab.terminalRootPane) {
        for (const sid of collectTerminalSessionIdsWithSaved(tab)) (hidden ? sessions : visibleSessions).add(sid);
        continue;
      }
      for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
        if (!hidden && !rendersTerminal(leaf)) continue;
        if (!hidden && isPointerLeaf(layout.id, tab.id, leaf)) continue;
        for (const sid of [leaf.sessionId, leaf.savedSessionId]) {
          if (sid) (hidden ? sessions : visibleSessions).add(sid);
        }
      }
    }
  }
  return [...sessions].filter((sid) => !visibleSessions.has(sid)).sort();
}

/** 挂载一次（App 级）。订阅聚合变化，去抖后全量上报。 */
export function useHiddenSessionReporter(): void {
  useEffect(() => {
    if (!isTauriRuntime()) return;

    let timer: ReturnType<typeof setTimeout> | undefined;
    let lastReported = "";
    let lastHidden: readonly string[] = [];

    const computeHidden = (): string[] => {
      const panes = usePanesStore.getState();
      const owners = useSessionOwnershipStore.getState().owners;
      // 文档隐藏（主窗口最小化/切走）= 全部 tab 隐藏，但弹出标签例外；两个分支同一
      // 会话级口径：弹窗还显示着的会话不能因为主窗口里另一个引用而被掐断。
      return deriveHiddenSessions(
        useTabViewStateStore.getState().aggregate,
        panes.layouts,
        panes.currentLayoutId,
        panes.rootPane,
        (tabId) => panes.poppedOutTabs.has(tabId),
        document.visibilityState === "hidden",
        (layoutId, tabId, leaf) => findSessionPointer(panes, { layoutId, tabId, leafId: leaf.id }, leaf, owners) !== null,
      );
    };

    const report = () => {
      const hidden = computeHidden();
      lastHidden = hidden;
      const key = hidden.join(",");
      setHiddenTerminalOutputSessions(hidden);
      // 同值不重发：聚合高频变化，但 hidden 全集往往不变
      if (key === lastReported) return;
      lastReported = key;
      // best-effort 链路在前端的唯一观测点：不留痕的话「上报没生效」与
      // 「根本没发出去」无法区分。失败后清掉去重键，允许下次同值重试。
      void Promise.resolve(
        invokeIfTauri("set_hidden_terminal_sessions", { sessions: hidden }),
      ).catch((error) => {
        lastReported = "";
        handleErrorSilent(error, "report hidden sessions");
      });
    };

    const schedule = (immediate = false) => {
      if (timer) clearTimeout(timer);
      if (immediate) {
        timer = undefined;
        report();
        return;
      }
      timer = setTimeout(report, REPORT_DEBOUNCE_MS);
    };

    const onDocumentVisibilityChange = () => schedule(true);

    // 解除隐藏不走去抖：视图一可见就会请求恢复快照，daemon 恢复投递若排在其后，
    // 这段输出既不在快照里也收不到。新增隐藏仍去抖，高频切换不必每次打到 daemon。
    const unsubscribe = useTabViewStateStore.subscribe(() => {
      const next = new Set(computeHidden());
      schedule(lastHidden.some((sessionId) => !next.has(sessionId)));
    });
    // poppedOutTabs 的翻转也影响派生（弹出/收回不经过可见性聚合），
    // 同值去抖比较会吸收无关的 panes store 变化。
    const unsubscribePanes = usePanesStore.subscribe(() => schedule());
    // 归属变化会把格子在真实视图/指针视图之间切换，影响会话级可见性。
    const unsubscribeOwnership = useSessionOwnershipStore.subscribe(() => schedule());
    document.addEventListener("visibilitychange", onDocumentVisibilityChange);
    schedule();

    return () => {
      unsubscribe();
      unsubscribePanes();
      unsubscribeOwnership();
      document.removeEventListener("visibilitychange", onDocumentVisibilityChange);
      if (timer) clearTimeout(timer);
    };
  }, []);
}
