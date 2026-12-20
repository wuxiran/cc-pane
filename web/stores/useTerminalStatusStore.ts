import { create } from "zustand";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { registerSessionScopedResource } from "@/lib/tabLifecycle/sessionScopedResources";
import type { OscProgressBadge, TerminalStatusType, TerminalStatusInfo } from "@/types";
import { killedSessions, terminalService } from "@/services/terminalService";
import { isTauriRuntime, listenWebviewIfTauri } from "@/services/runtime";
import { startVisibleInterval } from "@/utils/visibleInterval";

const STATUS_REFRESH_INTERVAL_MS = 15000;

interface TerminalStatusState {
  statusMap: Map<string, TerminalStatusInfo>;
  _unlisten: UnlistenFn | null;
  /** 停止 idle 校正轮询（仅页面可见时运行）。 */
  _idleCheckInterval: (() => void) | null;
  _initialized: boolean;
  getStatus: (sessionId: string | null) => TerminalStatusType | null;
  /** OSC 9;4 进度徽章（F5）；null = 无信号。独立于 getStatus，绝不参与状态判定。 */
  getOscProgress: (sessionId: string | null) => OscProgressBadge | null;
  removeSession: (sessionId: string) => void;
  markSessionLive: (sessionId: string) => void;
  replaceLiveStatuses: (statuses: TerminalStatusInfo[]) => void;
  refreshLiveStatuses: () => Promise<void>;
  init: () => Promise<void>;
  cleanup: () => void;
}

export const useTerminalStatusStore = create<TerminalStatusState>((set, get) => ({
  statusMap: new Map(),
  _unlisten: null,
  _idleCheckInterval: null,
  _initialized: false,

  getStatus: (sessionId) => {
    if (!sessionId) return null;
    return get().statusMap.get(sessionId)?.status ?? null;
  },

  getOscProgress: (sessionId) => {
    if (!sessionId) return null;
    return get().statusMap.get(sessionId)?.oscProgress ?? null;
  },

  removeSession: (sessionId) => {
    set((state) => {
      const newMap = new Map(state.statusMap);
      newMap.delete(sessionId);
      return { statusMap: newMap };
    });
  },

  markSessionLive: (sessionId) => {
    // 后台恢复新建会话后立即把它标记为 live，避免等下一次刷新/事件之前
    // findLiveSavedSessionId 读不到该会话而误判为非 live。
    set((state) => {
      if (state.statusMap.has(sessionId)) return state;
      const newMap = new Map(state.statusMap);
      newMap.set(sessionId, {
        sessionId,
        status: "idle",
        lastOutputAt: Date.now(),
        updatedAt: Date.now(),
      });
      return { statusMap: newMap };
    });
  },

  replaceLiveStatuses: (statuses) => {
    set({
      statusMap: new Map(
        statuses
          .filter((info) => info.status !== "exited" && !killedSessions.has(info.sessionId))
          .map((info) => [info.sessionId, info]),
      ),
    });
  },

  refreshLiveStatuses: async () => {
    try {
      const statuses = await terminalService.getAllStatus();
      if (!Array.isArray(statuses)) return;
      get().replaceLiveStatuses(statuses);
    } catch {
      // Best effort only. Live terminal events still update the map.
    }
  },

  init: async () => {
    if (get()._initialized) return;
    set({ _initialized: true });

    await get().refreshLiveStatuses();

    let unlistenFn: UnlistenFn;
    try {
      unlistenFn = await listenWebviewIfTauri<TerminalStatusInfo>("terminal-status", (event) => {
        if (killedSessions.has(event.payload.sessionId)) return;
        const current = get().statusMap.get(event.payload.sessionId);
        if (
          current &&
          current.status === event.payload.status &&
          current.statusSource === event.payload.statusSource &&
          current.updatedAt === event.payload.updatedAt &&
          current.currentToolName === event.payload.currentToolName &&
          current.currentToolUseId === event.payload.currentToolUseId &&
          current.currentToolSummary === event.payload.currentToolSummary &&
          current.oscProgress?.state === event.payload.oscProgress?.state &&
          current.oscProgress?.progress === event.payload.oscProgress?.progress &&
          current.resourcePolicy?.outcome === event.payload.resourcePolicy?.outcome &&
          current.resourcePolicy?.reason === event.payload.resourcePolicy?.reason &&
          current.resourcePolicy?.ecoQos === event.payload.resourcePolicy?.ecoQos &&
          current.resourcePolicy?.lowerPriority === event.payload.resourcePolicy?.lowerPriority &&
          current.jobMemoryWarning?.bytes === event.payload.jobMemoryWarning?.bytes &&
          current.jobMemoryWarning?.limitBytes === event.payload.jobMemoryWarning?.limitBytes &&
          current.jobMemoryWarning?.at === event.payload.jobMemoryWarning?.at &&
          current.runtimeKind === event.payload.runtimeKind &&
          current.wslDistro === event.payload.wslDistro &&
          current.heavyQueue?.position === event.payload.heavyQueue?.position &&
          current.heavyQueue?.total === event.payload.heavyQueue?.total
        ) {
          return;
        }
        set((state) => {
          const newMap = new Map(state.statusMap);
          newMap.set(event.payload.sessionId, event.payload);
          return { statusMap: newMap };
        });
      });
    } catch (error) {
      // internals 未就绪 / 监听注册失败：回滚 _initialized 以便后续可重试，
      // 且不抛出 unhandled rejection（调用方 void init() 收不到错误）。
      console.warn("[terminal-status] failed to subscribe to terminal-status:", error);
      set({ _initialized: false });
      return;
    }
    set({ _unlisten: unlistenFn });

    // Web runtime 没有 Tauri event bridge，用 HTTP 轮询兜底；桌面则事件 + 轮询校正。
    const stopIdleCheck = startVisibleInterval(() => {
      const now = Date.now();
      set((state) => {
        let changed = false;
        const newMap = new Map(state.statusMap);
        for (const [sessionId, info] of newMap) {
          if (info.status === "active" && now - info.lastOutputAt > 30000) {
            newMap.set(sessionId, { ...info, status: "idle" });
            changed = true;
          }
        }
        return changed ? { statusMap: newMap } : state;
      });
      void get().refreshLiveStatuses();
    }, isTauriRuntime() ? STATUS_REFRESH_INTERVAL_MS : 3000);
    set({ _idleCheckInterval: stopIdleCheck });
  },

  cleanup: () => {
    const state = get();
    if (state._unlisten) {
      state._unlisten();
    }
    if (state._idleCheckInterval) {
      state._idleCheckInterval();
    }
    set({
      _unlisten: null,
      _idleCheckInterval: null,
      _initialized: false,
    });
  },
}));

registerSessionScopedResource({
  name: "terminalStatus",
  dispose: (sessionId) => useTerminalStatusStore.getState().removeSession(sessionId),
});
