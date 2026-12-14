/**
 * 工作台 store（docs/118）。任务表只来自后端 `workbench_list_tasks`（真实会话，状态实时推导），
 * 前端不自己推导状态：后端发 `workbench-changed`、或终端状态变化时，防抖后整表重拉。
 */
import { create } from "zustand";
import { workbenchService } from "@/services/workbenchService";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { isTauriRuntime } from "@/services/runtime";
import type { TaskThread } from "@/types/workbench";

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

interface WorkbenchStoreState {
  threads: TaskThread[];
  loaded: boolean;
  error: string | null;
  /** 让画布飞到这张卡（侧栏「去工作台」、计数胶囊点击） */
  focusRequest: { taskId: string; nonce: number } | null;
  recap: WorkbenchRecap | null;
  homeMode: HomeMode;
  setHomeMode: (mode: HomeMode) => void;
  load: () => Promise<void>;
  /** 订阅后端事件与终端状态（引用计数，多处挂载共享一份订阅）。返回取消函数。 */
  init: () => () => void;
  applyThread: (thread: TaskThread) => void;
  removeThread: (id: string) => void;
  requestFocus: (taskId: string) => void;
  showRecap: (recap: Omit<WorkbenchRecap, "shownAt">) => void;
  dismissRecap: () => void;
}

let subscribers = 0;
let teardown: (() => void) | null = null;
let inflight: Promise<void> | null = null;
let reloadQueued = false;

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

  init: () => {
    subscribers += 1;
    if (subscribers === 1) teardown = startSubscriptions(() => void get().load());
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

  requestFocus: (taskId) =>
    set((state) => ({ focusRequest: { taskId, nonce: (state.focusRequest?.nonce ?? 0) + 1 } })),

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

function startSubscriptions(reload: () => void): () => void {
  reload();
  let disposed = false;
  // 退订是异步的：退订生效前到达的事件不能再排一次重拉。
  const guarded = () => {
    if (!disposed) reload();
  };
  const onChanged = debounce(guarded, CHANGED_RELOAD_DEBOUNCE_MS);
  const onStatus = debounce(guarded, STATUS_RELOAD_DEBOUNCE_MS);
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
    if (state.statusMap !== previous.statusMap) onStatus.call();
  });
  const interval = setInterval(reload, PERIODIC_RELOAD_MS);
  return () => {
    disposed = true;
    onChanged.cancel();
    onStatus.cancel();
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
  useWorkbenchStore.setState({
    threads: [],
    loaded: false,
    error: null,
    focusRequest: null,
    recap: null,
    homeMode: "workbench",
  });
}
