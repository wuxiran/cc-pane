/**
 * 工作台 store（docs/118）。任务表只来自后端 `workbench_list_tasks`（真实会话，状态实时推导），
 * 前端不自己推导状态：后端发 `workbench-changed`、或终端状态变化时，防抖后整表重拉。
 */
import { create } from "zustand";
import { workbenchService } from "@/services/workbenchService";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { isTauriRuntime } from "@/services/runtime";
import type { TaskThread } from "@/types/workbench";
import type { TerminalStatusInfo } from "@/types";

/** 终端状态事件很密（每次跃迁一条），合并成一次重拉。 */
export const STATUS_RELOAD_DEBOUNCE_MS = 400;
export const CHANGED_RELOAD_DEBOUNCE_MS = 120;
/** 慢速兜底刷新：稍后提醒到期、老化天数这类不由事件驱动的变化。 */
export const PERIODIC_RELOAD_MS = 60_000;

/** 首页显示什么：工作台（默认）还是原来的概览仪表盘。 */
export type HomeMode = "workbench" | "overview";
export const HOME_MODE_STORAGE_KEY = "cc-panes:home-mode";

function readHomeMode(): HomeMode {
  try {
    return globalThis.localStorage?.getItem(HOME_MODE_STORAGE_KEY) === "overview" ? "overview" : "workbench";
  } catch {
    return "workbench";
  }
}

function writeHomeMode(mode: HomeMode): void {
  try {
    globalThis.localStorage?.setItem(HOME_MODE_STORAGE_KEY, mode);
  } catch {
    // 存不下就只在本次会话生效
  }
}

/** 「带我去」后在目标窗格顶部显示的回顾横幅（docs/118 §7.3）。 */
export interface WorkbenchRecap {
  taskId: string;
  sessionId: string;
  title: string;
  stoppedAt: string | null;
  question: string | null;
  shownAt: number;
}

/** 工作台的三个视图：画布 / 时间线 / 切换图。 */
export type WorkbenchFocusView = "canvas" | "timeline" | "switch";

/** 让工作台定位到某张卡；给了 view 就先切到那个视图（例如自动切段提示的「看切换图」）。 */
export interface WorkbenchFocusRequest {
  taskId: string;
  nonce: number;
  view?: WorkbenchFocusView;
}

interface WorkbenchStoreState {
  threads: TaskThread[];
  loaded: boolean;
  error: string | null;
  /** 让画布飞到这张卡（侧栏「去工作台」、计数胶囊点击、自动切段提示） */
  focusRequest: WorkbenchFocusRequest | null;
  recap: WorkbenchRecap | null;
  homeMode: HomeMode;
  setHomeMode: (mode: HomeMode) => void;
  load: () => Promise<void>;
  /** 对账已经活着的 agent 会话（启动时、发现新会话时、慢速兜底）。失败只记日志。 */
  reconcile: () => Promise<void>;
  /** 订阅后端事件与终端状态（引用计数，多处挂载共享一份订阅）。返回取消函数。 */
  init: () => () => void;
  applyThread: (thread: TaskThread) => void;
  removeThread: (id: string) => void;
  requestFocus: (taskId: string, view?: WorkbenchFocusView) => void;
  showRecap: (recap: Omit<WorkbenchRecap, "shownAt">) => void;
  dismissRecap: () => void;
}

let subscribers = 0;
let teardown: (() => void) | null = null;
let inflight: Promise<void> | null = null;
let reloadQueued = false;
let reconciling: Promise<void> | null = null;
/** 已经对账过的会话：只有「没见过的会话」出现才触发一次对账，状态跃迁不触发。 */
const reconcileSeen = new Set<string>();

/** 终端状态表里、还没对账过也不在任何任务里的活会话。 */
export function unseenLiveSessions(
  statusMap: ReadonlyMap<string, TerminalStatusInfo>,
  threads: readonly TaskThread[],
  seen: ReadonlySet<string>,
): string[] {
  if (!(statusMap instanceof Map)) return [];
  const known = new Set<string>();
  for (const thread of threads) for (const session of thread.sessions) known.add(session.sessionId);
  const result: string[] = [];
  for (const [sessionId, info] of statusMap) {
    if (info.status === "exited" || known.has(sessionId) || seen.has(sessionId)) continue;
    result.push(sessionId);
  }
  return result;
}

function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}

export const useWorkbenchStore = create<WorkbenchStoreState>((set, get) => ({
  threads: [],
  loaded: false,
  error: null,
  focusRequest: null,
  recap: null,
  homeMode: readHomeMode(),

  setHomeMode: (mode) => {
    writeHomeMode(mode);
    set({ homeMode: mode });
  },

  load: async () => {
    if (!isTauriRuntime()) {
      set({ loaded: true });
      return;
    }
    // 正在拉时再来一次请求：排队一次，拉完再拉（不并发、不丢最后一次变化）。
    if (inflight) {
      reloadQueued = true;
      return inflight;
    }
    inflight = (async () => {
      try {
        const threads = await workbenchService.listTasks();
        set({ threads: Array.isArray(threads) ? threads : [], loaded: true, error: null });
      } catch (error) {
        set({ loaded: true, error: errorMessage(error) });
      } finally {
        inflight = null;
        if (reloadQueued) {
          reloadQueued = false;
          void get().load();
        }
      }
    })();
    return inflight;
  },

  reconcile: async () => {
    if (!isTauriRuntime()) return;
    if (reconciling) return reconciling;
    reconciling = (async () => {
      try {
        // 有新接入时后端会发 workbench-changed，订阅那边会重拉
        await workbenchService.reconcile();
      } catch (error) {
        console.warn("[workbench] reconcile failed:", errorMessage(error));
      } finally {
        reconciling = null;
      }
    })();
    return reconciling;
  },

  init: () => {
    subscribers += 1;
    if (subscribers === 1) {
      teardown = startSubscriptions(
        () => void get().load(),
        () => get().reconcile(),
        () => get().threads,
      );
    }
    return () => {
      subscribers = Math.max(0, subscribers - 1);
      if (subscribers === 0 && teardown) {
        teardown();
        teardown = null;
      }
    };
  },

  applyThread: (thread) =>
    set((state) => {
      const index = state.threads.findIndex((item) => item.id === thread.id);
      if (index === -1) return { threads: [...state.threads, thread] };
      const threads = state.threads.slice();
      threads[index] = thread;
      return { threads };
    }),

  removeThread: (id) => set((state) => ({ threads: state.threads.filter((thread) => thread.id !== id) })),

  requestFocus: (taskId, view) =>
    set((state) => ({
      focusRequest: { taskId, nonce: (state.focusRequest?.nonce ?? 0) + 1, ...(view ? { view } : {}) },
    })),

  showRecap: (recap) => set({ recap: { ...recap, shownAt: Date.now() } }),

  dismissRecap: () => set({ recap: null }),
}));

function debounce(fn: () => void, ms: number): { call: () => void; cancel: () => void } {
  let timer: ReturnType<typeof setTimeout> | null = null;
  return {
    call: () => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        fn();
      }, ms);
    },
    cancel: () => {
      if (timer) clearTimeout(timer);
      timer = null;
    },
  };
}

function startSubscriptions(
  reload: () => void,
  reconcile: () => Promise<void>,
  threads: () => readonly TaskThread[],
): () => void {
  let disposed = false;
  // 先对账再拉：打开工作台时已经在跑的会话直接在卡上，不等它下一句话。
  void reconcile().finally(() => {
    if (!disposed) reload();
  });
  // 退订是异步的：退订生效前到达的事件不能再排一次重拉。
  const guarded = () => {
    if (!disposed) reload();
  };
  const onChanged = debounce(guarded, CHANGED_RELOAD_DEBOUNCE_MS);
  const onStatus = debounce(guarded, STATUS_RELOAD_DEBOUNCE_MS);
  const onUnseen = debounce(() => {
    if (!disposed) void reconcile();
  }, STATUS_RELOAD_DEBOUNCE_MS);
  let unlisten: (() => void) | null = null;
  if (isTauriRuntime()) {
    void workbenchService
      .onChanged(() => {
        if (!disposed) onChanged.call();
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
  }
  // 状态推导依赖终端实时状态：终端状态表一变（新会话、跃迁、退出）就重拉。
  const unsubscribeStatus = useTerminalStatusStore.subscribe((state, previous) => {
    if (state.statusMap === previous.statusMap) return;
    onStatus.call();
    const unseen = unseenLiveSessions(state.statusMap, threads(), reconcileSeen);
    if (unseen.length > 0) {
      for (const sessionId of unseen) reconcileSeen.add(sessionId);
      onUnseen.call();
    }
  });
  // 慢速兜底：hook 没回到本进程、或还没说话的会话后来开口了
  const interval = setInterval(() => {
    void reconcile().finally(guarded);
  }, PERIODIC_RELOAD_MS);
  return () => {
    disposed = true;
    onChanged.cancel();
    onStatus.cancel();
    onUnseen.cancel();
    unsubscribeStatus();
    clearInterval(interval);
    unlisten?.();
  };
}

/** 测试用：重置模块级订阅状态。 */
export function resetWorkbenchStoreForTests(): void {
  teardown?.();
  teardown = null;
  subscribers = 0;
  inflight = null;
  reloadQueued = false;
  reconciling = null;
  reconcileSeen.clear();
  useWorkbenchStore.setState({
    threads: [],
    loaded: false,
    error: null,
    focusRequest: null,
    recap: null,
    homeMode: "workbench",
  });
}
