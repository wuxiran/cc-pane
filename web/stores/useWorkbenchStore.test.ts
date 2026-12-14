import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { makeThread } from "@/test/utils/workbenchFixtures";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import {
  CHANGED_RELOAD_DEBOUNCE_MS,
  HOME_MODE_STORAGE_KEY,
  resetWorkbenchStoreForTests,
  STATUS_RELOAD_DEBOUNCE_MS,
  useWorkbenchStore,
} from "./useWorkbenchStore";

const mockInvoke = invoke as ReturnType<typeof vi.fn>;
const mockListen = listen as unknown as ReturnType<typeof vi.fn>;

function listCalls(): number {
  return mockInvoke.mock.calls.filter(([cmd]) => cmd === "workbench_list_tasks").length;
}

describe("useWorkbenchStore", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mockInvoke.mockReset();
    mockInvoke.mockImplementation((cmd: string) =>
      cmd === "workbench_list_tasks" ? Promise.resolve([makeThread()]) : Promise.reject(new Error(cmd)),
    );
    resetWorkbenchStoreForTests();
  });

  afterEach(() => {
    resetWorkbenchStoreForTests();
    vi.useRealTimers();
  });

  it("load 拉取任务表；并发请求合并成一次、拉完再补一次", async () => {
    const first = useWorkbenchStore.getState().load();
    void useWorkbenchStore.getState().load();
    void useWorkbenchStore.getState().load();
    await first;
    await vi.runAllTimersAsync();
    expect(listCalls()).toBe(2);
    expect(useWorkbenchStore.getState()).toMatchObject({ loaded: true, error: null });
    expect(useWorkbenchStore.getState().threads.map((thread) => thread.id)).toEqual(["t1"]);
    expect(mockInvoke).toHaveBeenCalledWith("workbench_list_tasks", { query: null });
  });

  it("加载失败记录错误，不清空已有数据", async () => {
    await useWorkbenchStore.getState().load();
    mockInvoke.mockImplementation(() => Promise.reject(new Error("boom")));
    await useWorkbenchStore.getState().load();
    expect(useWorkbenchStore.getState().error).toBe("boom");
    expect(useWorkbenchStore.getState().threads).toHaveLength(1);
  });

  it("init 引用计数：多处挂载共享一份订阅，后端事件与终端状态变化防抖重拉", async () => {
    let changed: (() => void) | null = null;
    mockListen.mockImplementation((_event: string, handler: (event: { payload: unknown }) => void) => {
      changed = () => handler({ payload: { taskId: "t1" } });
      return Promise.resolve(() => undefined);
    });
    const stopA = useWorkbenchStore.getState().init();
    const stopB = useWorkbenchStore.getState().init();
    await vi.advanceTimersByTimeAsync(0);
    expect(mockListen).toHaveBeenCalledTimes(1);
    const base = listCalls();

    changed!();
    changed!();
    await vi.advanceTimersByTimeAsync(CHANGED_RELOAD_DEBOUNCE_MS + 1);
    expect(listCalls()).toBe(base + 1);

    useTerminalStatusStore.setState({ statusMap: { ...useTerminalStatusStore.getState().statusMap } });
    await vi.advanceTimersByTimeAsync(STATUS_RELOAD_DEBOUNCE_MS + 1);
    expect(listCalls()).toBe(base + 2);

    stopA();
    stopB();
    changed!();
    await vi.advanceTimersByTimeAsync(CHANGED_RELOAD_DEBOUNCE_MS + 1);
    expect(listCalls()).toBe(base + 2);
  });

  it("applyThread / removeThread / requestFocus / recap", () => {
    const store = useWorkbenchStore.getState();
    store.applyThread(makeThread({ id: "a" }));
    store.applyThread(makeThread({ id: "a", title: "renamed" }));
    expect(useWorkbenchStore.getState().threads).toEqual([expect.objectContaining({ id: "a", title: "renamed" })]);
    store.removeThread("a");
    expect(useWorkbenchStore.getState().threads).toEqual([]);

    store.requestFocus("x");
    store.requestFocus("x");
    expect(useWorkbenchStore.getState().focusRequest).toEqual({ taskId: "x", nonce: 2 });

    store.showRecap({ taskId: "x", sessionId: "s", title: "T", stoppedAt: null, question: null });
    expect(useWorkbenchStore.getState().recap).toMatchObject({ taskId: "x", sessionId: "s" });
    store.dismissRecap();
    expect(useWorkbenchStore.getState().recap).toBeNull();
  });

  it("首页模式记在本地", () => {
    useWorkbenchStore.getState().setHomeMode("overview");
    expect(localStorage.getItem(HOME_MODE_STORAGE_KEY)).toBe("overview");
    expect(useWorkbenchStore.getState().homeMode).toBe("overview");
    useWorkbenchStore.getState().setHomeMode("workbench");
    expect(localStorage.getItem(HOME_MODE_STORAGE_KEY)).toBe("workbench");
  });
});
