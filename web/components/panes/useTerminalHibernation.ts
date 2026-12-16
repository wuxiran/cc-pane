import {
  inputBlocksHibernation,
  useTerminalInputActivityStore,
} from "@/stores/useTerminalInputActivityStore";
import { useCallback, useEffect, useRef } from "react";
import type { Terminal } from "@xterm/xterm";
import type { SerializeAddon } from "@/lib/vendor/xterm-serialize/SerializeAddon";

import { getErrorMessage } from "@/utils";
import { terminalService } from "@/services/terminalService";
import type { TerminalRecoverySnapshot } from "@/types";
import { replayAttachedSession } from "./terminalReplay";
import { writeTerminalReplay } from "./terminalReplayChunks";
import {
  createTerminalBackgroundLifecycle,
  type TerminalBackgroundLifecycle,
} from "./terminalBackgroundLifecycle";
import { captureAndUploadCheckpoint } from "./terminalCheckpointUpload";
import { parkTerminal, terminalParkingRegistry } from "./terminalParking";
import { getParkDelayMs } from "./terminalParkingSettings";
import { serializeTerminalSnapshot } from "./terminalSnapshotModes";
import {
  createHibernatedTerminalState,
  type HibernatedTerminalState,
} from "./terminalHibernation";
import type { TerminalHiddenWriteBuffer } from "./terminalHiddenWriteBuffer";
import type { TerminalRendererController } from "./terminalRendererController";
import { withTerminalReplayPresentation } from "./terminalReplayPresentation";
import { restoreTerminalReplayGeometry, type ReplayGeometryTerminal } from "./terminalReplayGeometry";

interface RefValue<T> {
  current: T;
}
type HibernationLogger = (event: string, payload?: Record<string, unknown>) => void;

interface UseTerminalHibernationOptions {
  terminalInstanceRef: RefValue<Terminal | null>;
  currentSessionIdRef: RefValue<string | null>;
  serializeAddonRef: RefValue<SerializeAddon | null>;
  hiddenWriteBufferRef: RefValue<TerminalHiddenWriteBuffer | null>;
  rendererControllerRef: RefValue<TerminalRendererController | null>;
  isReconnectingRef: RefValue<boolean>;
  isDisconnectedRef: RefValue<boolean>;
  debugLog: HibernationLogger;
  /** epoch 自增：触发 TerminalView 的 init effect 整轮 teardown + 重建。 */
  bumpInstanceEpoch: () => void;
}

export interface TerminalHibernationHandle {
  /** 休眠中（init effect 应走轻量分支）。 */
  hibernatedStateRef: RefValue<HibernatedTerminalState | null>;
  /** 唤醒交接（init attach 分支优先回放它）。 */
  wakeStateRef: RefValue<HibernatedTerminalState | null>;
  /** 每次 render 汇报可见性（幂等），驱动 1s 挂 WebGL / 30s 停泊 / 30min 休眠三档定时器。 */
  notifyVisibility: (visible: boolean) => void;
}

/**
 * 后台标签分层降档（docs/71 §3.1，docs/107 P1）：1s 挂 WebGL，30s 停泊，30min 休眠。
 * 停泊 = 不序列化的休眠（`terminalParking.ts`）；隐藏数超上限时注册表按 LRU 提前停泊。
 *
 * Tier2 休眠：serialize 全量缓冲 → 交接给 hibernatedStateRef → epoch 自增。
 * 旧 init effect 的 cleanup 完整销毁 xterm/renderer/订阅；新一轮 effect 见到
 * hibernatedStateRef 走轻量分支（只收集输出，不构造实例）。
 * 唤醒：休眠数据移交 wakeStateRef，epoch 自增让 init 全量重建并回放。
 */
export function useTerminalHibernation({
  terminalInstanceRef,
  currentSessionIdRef,
  serializeAddonRef,
  hiddenWriteBufferRef,
  rendererControllerRef,
  isReconnectingRef,
  isDisconnectedRef,
  debugLog,
  bumpInstanceEpoch,
}: UseTerminalHibernationOptions): TerminalHibernationHandle {
  const hibernatedStateRef = useRef<HibernatedTerminalState | null>(null);
  const wakeStateRef = useRef<HibernatedTerminalState | null>(null);
  const backgroundLifecycleRef = useRef<TerminalBackgroundLifecycle | null>(null);

  const hibernateNow = useCallback(() => {
    const term = terminalInstanceRef.current;
    const sessionId = currentSessionIdRef.current;
    const serialize = serializeAddonRef.current;
    if (!term || !sessionId || !serialize || hibernatedStateRef.current) return;
    // 重连中 / 已断开的 SSH 视图不休眠：doReconnect 持有 term 引用，销毁会竞态。
    if (isReconnectingRef.current || isDisconnectedRef.current) return;
    // 轴1 输入豁免（docs/78 归段设计）：落在忙碌段的近期输入是**草稿**——
    // 用户正在给一个干活中的 agent 写东西，休眠会把没提交的输入连带 xterm
    // 一起序列化掉。waitingInput 段的输入是「已答完那个问题」，不豁免——
    // 否则确认过一次权限的会话永远不休眠。跳过本次即可：定时器下轮再判。
    const inputEntry = useTerminalInputActivityStore.getState().getEntry(sessionId);
    if (inputBlocksHibernation(inputEntry)) {
      debugLog("hibernate.skipped.input-active", { sessionId });
      return;
    }

    let base: string;
    try {
      base = serializeTerminalSnapshot(term, serialize);
    } catch (error) {
      debugLog("hibernate.serialize.failed", { error: getErrorMessage(error) });
      return;
    }
    // M3b-2 触发点①：休眠 Tier2，serialize 已在手，fire-and-forget 上传（不阻塞
    // 休眠）。照片必须是拼接积压**之前**的产物——积压是尚未写入 xterm 的字节，
    // 不属于「seq ≤ anchor 的渲染效果」；有积压时 seq 记账已失效，内部自动 skip。
    void captureAndUploadCheckpoint(sessionId, term, serialize, {
      reason: "hibernate-tier2",
      snapshotAnsi: base,
    });
    // 休眠时点的积压排在 serialize 产物之后（都是成品 VT 流，直接拼接保序）。
    // 积压已溢出（带缺口）时不可入基底——整体作废，唤醒改走 snapshot。
    const backlogOverflowed = hiddenWriteBufferRef.current?.didOverflow() ?? false;
    const backlog = hiddenWriteBufferRef.current?.drain();
    if (backlog && !backlogOverflowed) base += backlog;

    hibernatedStateRef.current = createHibernatedTerminalState({
      sessionId,
      base,
      cols: term.cols,
      rows: term.rows,
      onOverflow: () => {
        debugLog("hibernate.overflow", { hibernateSessionId: sessionId });
      },
    });
    if (backlogOverflowed) hibernatedStateRef.current.markDesynced();
    debugLog("hibernate.begin", {
      hibernateSessionId: sessionId,
      baseChars: base.length,
      cols: term.cols,
      rows: term.rows,
    });
    bumpInstanceEpoch();
  }, [
    bumpInstanceEpoch,
    currentSessionIdRef,
    debugLog,
    hiddenWriteBufferRef,
    isDisconnectedRef,
    isReconnectingRef,
    serializeAddonRef,
    terminalInstanceRef,
  ]);

  const wakeFromHibernation = useCallback(() => {
    const hibernated = hibernatedStateRef.current;
    if (!hibernated) return;
    hibernatedStateRef.current = null;
    wakeStateRef.current = hibernated;
    debugLog("hibernate.wake", {
      wakeSessionId: hibernated.sessionId,
      pendingChars: hibernated.pendingChars(),
      overflowed: hibernated.didOverflow(),
    });
    bumpInstanceEpoch();
  }, [bumpInstanceEpoch, debugLog]);

  const parkOwnerRef = useRef<object>({});
  const parkNow = useCallback((reason: "park-timer" | "park-evict") => {
    const parked = parkTerminal({
      terminalInstanceRef,
      currentSessionIdRef,
      hibernatedStateRef,
      isReconnectingRef,
      isDisconnectedRef,
      debugLog,
      bumpInstanceEpoch,
      reason,
    });
    if (parked) terminalParkingRegistry.notifyParked(parkOwnerRef.current);
    return parked;
  }, [
    bumpInstanceEpoch,
    currentSessionIdRef,
    debugLog,
    isDisconnectedRef,
    isReconnectingRef,
    terminalInstanceRef,
  ]);

  const hibernateNowRef = useRef(hibernateNow);
  const wakeFromHibernationRef = useRef(wakeFromHibernation);
  const parkNowRef = useRef(parkNow);
  hibernateNowRef.current = hibernateNow;
  wakeFromHibernationRef.current = wakeFromHibernation;
  parkNowRef.current = parkNow;

  const notifyVisibility = useCallback(
    (visible: boolean) => {
      if (visible) {
        rendererControllerRef.current?.resumeWebgl("view-visible");
        terminalParkingRegistry.notifyVisible(parkOwnerRef.current);
        // 注册表逐出的停泊不经 lifecycle 计时，可见即唤醒（幂等，无容器时 no-op）。
        if (hibernatedStateRef.current) wakeFromHibernationRef.current();
      } else if (hibernatedStateRef.current) {
        terminalParkingRegistry.notifyParked(parkOwnerRef.current);
      } else {
        terminalParkingRegistry.notifyHidden(parkOwnerRef.current, () => parkNowRef.current("park-evict"));
      }
      // 回调走 ref 蹦床：本函数在每次 render 被调用，notifyVisibility 幂等。
      backgroundLifecycleRef.current ??= createTerminalBackgroundLifecycle({
        parkDelayMs: getParkDelayMs(),
        onPark: () => parkNowRef.current("park-timer"),
        onParkRestore: () => wakeFromHibernationRef.current(),
        onTier1: () => {
          rendererControllerRef.current?.suspendWebgl("background");
          // M3b-2 触发点②：隐藏 1s 边沿补拍——xterm 还活着，休眠（Tier2）
          // 仍有近 30min 才到，先抢一张。守卫（无锚点/去抖/无实例）在内部。
          const checkpointSessionId = currentSessionIdRef.current;
          if (checkpointSessionId) {
            void captureAndUploadCheckpoint(
              checkpointSessionId,
              terminalInstanceRef.current,
              serializeAddonRef.current,
              { reason: "hidden-tier1-edge" },
            );
          }
        },
        onTier1Restore: () => rendererControllerRef.current?.resumeWebgl("foreground"),
        onTier2: () => hibernateNowRef.current(),
        onTier2Restore: () => wakeFromHibernationRef.current(),
      });
      backgroundLifecycleRef.current.notifyVisibility(visible);
    },
    [currentSessionIdRef, rendererControllerRef, serializeAddonRef, terminalInstanceRef],
  );

  // 组件级定时器随卸载销毁（React 19 dev 双挂载下重建无害：notifyVisibility 幂等）。
  useEffect(() => {
    return () => {
      backgroundLifecycleRef.current?.dispose();
      backgroundLifecycleRef.current = null;
      terminalParkingRegistry.notifyVisible(parkOwnerRef.current);
      hibernatedStateRef.current = null;
      wakeStateRef.current = null;
    };
  }, []);

  return { hibernatedStateRef, wakeStateRef, notifyVisibility };
}

interface CollectHibernatedOutputOptions {
  hibernated: HibernatedTerminalState;
  renderTerminalData: (data: string) => string;
  /** 休眠期间维持会话归属（focus/imperative API 判定用），清理时置空。 */
  currentSessionIdRef: RefValue<string | null>;
  isSshRef: RefValue<boolean>;
  onReconnectRef: RefValue<(() => Promise<string | null>) | null | undefined>;
  /** SSH 且可重连的视图退出时置真（与前台退出路径口径一致），唤醒后重连链路才接得上。 */
  isDisconnectedRef: RefValue<boolean>;
  onSessionExited: (exitCode: number) => void;
}

/**
 * 休眠态的轻量会话订阅：不构造 xterm，把输出（经 renderTerminalData 渲染后）
 * 收进休眠容器（保序、有上限），退出记录到容器并回调上层。
 * desync 也必须订阅——休眠期间镜像流跳段的话容器已带缺口，作废改走 snapshot。
 * 返回清理函数。
 */
export function collectHibernatedOutput({
  hibernated,
  renderTerminalData,
  currentSessionIdRef,
  isSshRef,
  onReconnectRef,
  isDisconnectedRef,
  onSessionExited,
}: CollectHibernatedOutputOptions): () => void {
  currentSessionIdRef.current = hibernated.sessionId;
  let cancelled = false;
  const unsubs: Array<() => void> = [];
  const track = (registration: Promise<() => void>) => {
    void registration.then((unsub) => {
      if (cancelled) unsub();
      else unsubs.push(unsub);
    });
  };
  track(
    terminalService.registerOutput(hibernated.sessionId, (data) => {
      const rendered = renderTerminalData(data);
      if (rendered) hibernated.appendRendered(rendered);
    }),
  );
  track(
    terminalService.registerExit(hibernated.sessionId, (exitCode) => {
      hibernated.recordExit(exitCode);
      if (isSshRef.current && onReconnectRef.current) {
        isDisconnectedRef.current = true;
      }
      onSessionExited(exitCode);
    }),
  );
  track(
    terminalService.registerDesync(hibernated.sessionId, () => {
      hibernated.markDesynced();
    }),
  );
  return () => {
    cancelled = true;
    for (const unsub of unsubs) unsub();
    unsubs.length = 0;
    currentSessionIdRef.current = null;
  };
}

interface ReplayHibernationWakeOptions {
  canWrite?: () => boolean;
  wake: HibernatedTerminalState;
  term: Pick<Terminal, "writeln"> & ReplayGeometryTerminal;
  /** 已是成品 VT 流，不可二次渲染。 */
  writeTerminalData: (data: string) => Promise<void>;
  syncTrackedBufferType: (reason: string) => void;
  /** 休眠溢出/desync 时的兜底：走后端 replay snapshot。 */
  replayFromSnapshot: () => Promise<void>;
  /** SSH 且可重连的视图：退出横幅后补重连提示（与前台退出路径口径一致）。 */
  showReconnectHint: boolean;
  debugLog: HibernationLogger;
}

/**
 * 唤醒回放：休眠容器完整则直接回放（全量历史，超出后端 8MB 窗口也不丢）；
 * 溢出/desync 则走后端 snapshot。休眠期间会话已退出时补退出横幅
 * （onSessionExited 在休眠期已回调，不重复）。
 */
export async function replayHibernationWake({
  canWrite,
  wake,
  term,
  writeTerminalData,
  syncTrackedBufferType,
  replayFromSnapshot,
  showReconnectHint,
  debugLog,
}: ReplayHibernationWakeOptions): Promise<void> {
  if (canWrite && !canWrite()) throw new Error("Terminal replay cancelled");
  // Keep the last known grid even when the daemon can only return a raw delta.
  // A checkpoint, when available, supplies its own authoritative geometry below.
  restoreTerminalReplayGeometry(term, wake);
  const wakeData = wake.wakeData();
  if (wakeData !== null) {
    if (wakeData) {
      await writeTerminalReplay(wakeData, writeTerminalData, { canWrite });
    }
    syncTrackedBufferType("hibernation.wake");
    debugLog("hibernate.wake.replayed", {
      wakeSessionId: wake.sessionId,
      dataLength: wakeData.length,
    });
  } else {
    await replayFromSnapshot();
  }
  const wakeExitCode = wake.exitCode();
  if (wakeExitCode !== null) {
    term.writeln(`\r\n\x1b[33mProcess exited with code ${wakeExitCode}\x1b[0m`);
    if (showReconnectHint) {
      term.writeln("\x1b[36m[Disconnected] Press Enter to reconnect, or Ctrl+C to close.\x1b[0m");
    }
  }
}

interface ReplayAttachOrWakeOptions {
  canWrite?: () => boolean;
  term: Terminal;
  sessionId: string;
  /** 休眠唤醒交接；普通 attach 传 null。 */
  wake: HibernatedTerminalState | null;
  getRecoverySnapshot: (sessionId: string) => Promise<TerminalRecoverySnapshot | null>;
  renderTerminalData: (data: string) => string;
  /** photo 管道渲染：只剥 SGR 背景色，不做 alt-screen 剥离（见 stripSgrBackgroundColors）。 */
  renderCheckpointData: (data: string) => string;
  writeTerminalData: (data: string) => Promise<void>;
  syncTrackedBufferType: (reason: string) => void;
  showReconnectHint: boolean;
  debugLog: HibernationLogger;
}

/** attach 分支的回放选路：休眠容器优先，普通 attach / 溢出走后端 snapshot。 */
export function replayAttachOrWake(options: ReplayAttachOrWakeOptions): Promise<void> {
  return withTerminalReplayPresentation(options.term, () => restoreAttachOrWake(options));
}

async function restoreAttachOrWake({
  canWrite,
  term,
  sessionId,
  wake,
  getRecoverySnapshot,
  renderTerminalData,
  renderCheckpointData,
  writeTerminalData,
  syncTrackedBufferType,
  showReconnectHint,
  debugLog,
}: ReplayAttachOrWakeOptions): Promise<void> {
  const replayFromSnapshot = async () => {
    await replayAttachedSession({
      canWrite,
      term,
      sessionId,
      getRecoverySnapshot,
      // 双管道（裁决 B）：delta 过 renderTerminalData；photo 是成品 VT，
      // 只过 renderCheckpointData（剥背景色，不剥 alt-screen）。
      writeData: (data) => {
        const renderedData = renderTerminalData(data);
        return renderedData ? writeTerminalData(renderedData) : Promise.resolve();
      },
      writeCheckpointData: (data) => writeTerminalData(renderCheckpointData(data)),
      syncTrackedBufferType,
      debugLog,
    });
  };
  if (wake) {
    await replayHibernationWake({
      canWrite,
      wake,
      term,
      writeTerminalData,
      syncTrackedBufferType,
      replayFromSnapshot,
      showReconnectHint,
      debugLog,
    });
  } else {
    await replayFromSnapshot();
  }
}
