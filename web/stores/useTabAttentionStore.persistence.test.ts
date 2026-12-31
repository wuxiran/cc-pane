import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TAB_ATTENTION_STORAGE_KEY, useTabAttentionStore as store } from "./useTabAttentionStore";

beforeEach(() => {
  store.setState({ entries: {} });
  localStorage.removeItem(TAB_ATTENTION_STORAGE_KEY);
});

afterEach(() => {
  vi.restoreAllMocks();
});

async function reopenStore() {
  const saved = localStorage.getItem(TAB_ATTENTION_STORAGE_KEY);
  store.setState({ entries: {} });
  if (saved !== null) localStorage.setItem(TAB_ATTENTION_STORAGE_KEY, saved);
  await store.persist.rehydrate();
}

async function restoreState(state: unknown) {
  localStorage.setItem(TAB_ATTENTION_STORAGE_KEY, JSON.stringify({ state, version: 0 }));
  await store.persist.rehydrate();
}

function failStorageMethod(method: "getItem" | "setItem" | "removeItem") {
  const storage = window.localStorage;
  vi.spyOn(window, "localStorage", "get").mockReturnValue({
    get length() { return storage.length; },
    clear: () => storage.clear(),
    key: (index) => storage.key(index),
    getItem: (name) => storage.getItem(name),
    setItem: (name, value) => storage.setItem(name, value),
    removeItem: (name) => storage.removeItem(name),
    [method]: () => { throw new Error("Storage unavailable"); },
  });
  return vi.spyOn(console, "warn").mockImplementation(() => {});
}

describe("完成提醒持久化", () => {
  it("只保存完成提醒的标签和时间", () => {
    store.getState().markAttention("done", "completed", 100);
    store.getState().markAttention("error", "error", 200);
    store.getState().markAttention("waiting", "waiting-input", 300);

    expect(JSON.parse(localStorage.getItem(TAB_ATTENTION_STORAGE_KEY)!)).toEqual({
      state: { entries: { done: { reason: "completed", at: 100 } } },
      version: 0,
    });
  });

  it("重新打开后恢复完成提醒，实时错误和等待输入不恢复", async () => {
    store.getState().markAttention("done", "completed", 100);
    store.getState().markAttention("error", "error", 200);
    store.getState().markAttention("waiting", "waiting-input", 300);

    await reopenStore();

    expect(store.getState().entries).toEqual({ done: { reason: "completed", at: 100 } });
  });

  it.each(["acknowledge", "close"])("%s 后重新打开不会恢复已清除的完成提醒", async (action) => {
    store.getState().markAttention("done", "completed", 100);
    store.getState().markAttention("other", "completed", 200);
    if (action === "acknowledge") store.getState().acknowledgeCompletion("done", 100);
    else store.getState().clearAttention("done");

    await reopenStore();

    expect(store.getState().entries).toEqual({ other: { reason: "completed", at: 200 } });
  });

  it("过期确认不能删除持久化的新完成事件", async () => {
    store.getState().markAttention("done", "completed", 100);
    store.getState().markAttention("done", "completed", 200);
    store.getState().acknowledgeCompletion("done", 100);

    await reopenStore();

    expect(store.getState().getAttention("done")).toEqual({ reason: "completed", at: 200 });
  });

  it("升级为实时错误后不恢复旧完成事件", async () => {
    store.getState().markAttention("done", "completed", 100);
    store.getState().markAttention("done", "error", 200);

    await reopenStore();

    expect(store.getState().entries).toEqual({});
  });

  it("恢复仅提取合法完成数据，保留可调用的操作", async () => {
    await restoreState({
      entries: {
        done: { reason: "completed", at: 100, output: "discarded" },
        error: { reason: "error", at: 100 },
        waiting: { reason: "waiting-input", at: 100 },
        unknown: { reason: "unknown", at: 100 },
        missing: { reason: "completed" },
        text: { reason: "completed", at: "100" },
        negative: { reason: "completed", at: -1 },
        zero: { reason: "completed", at: 0 },
        fraction: { reason: "completed", at: 1.5 },
        overflow: { reason: "completed", at: Number.MAX_VALUE },
        nullEntry: null,
        array: [],
        "": { reason: "completed", at: 100 },
      },
      acknowledgeCompletion: "invalid",
    });

    expect(store.getState().entries).toEqual({ done: { reason: "completed", at: 100 } });
    store.getState().acknowledgeCompletion("done", 100);
    expect(store.getState().entries).toEqual({});
  });

  it.each([null, [], "invalid", 100, { entries: null }, { entries: [] }, { entries: "invalid" }])(
    "忽略损坏的数据结构 %j",
    async (state) => {
      await restoreState(state);

      expect(store.getState().entries).toEqual({});
      expect(store.persist.hasHydrated()).toBe(true);
    },
  );

  it("再次恢复不会覆盖运行中的新完成事件或错误", async () => {
    store.getState().markAttention("done", "completed", 300);
    store.getState().markAttention("error", "error", 300);

    await restoreState({ entries: {
      done: { reason: "completed", at: 100 },
      error: { reason: "completed", at: 100 },
      other: { reason: "completed", at: 200 },
    } });

    expect(store.getState().entries).toEqual({
      done: { reason: "completed", at: 300 },
      error: { reason: "error", at: 300 },
      other: { reason: "completed", at: 200 },
    });
  });

  it("损坏的 JSON 不影响内存操作，后续保存后可恢复", async () => {
    const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
    localStorage.setItem(TAB_ATTENTION_STORAGE_KEY, "{broken");

    await store.persist.rehydrate();

    expect(store.getState().entries).toEqual({});
    expect(warning).toHaveBeenCalled();
    store.getState().markAttention("done", "completed", 100);
    await reopenStore();
    expect(store.getState().getAttention("done")).toEqual({ reason: "completed", at: 100 });
  });

  it("无法读取本地存储时仍可完成恢复", async () => {
    const warning = failStorageMethod("getItem");

    await store.persist.rehydrate();

    expect(store.getState().entries).toEqual({});
    expect(store.persist.hasHydrated()).toBe(true);
    expect(warning).toHaveBeenCalled();
  });

  it("存储配额耗尽时仍能在内存标记和确认", () => {
    const warning = failStorageMethod("setItem");

    expect(() => store.getState().markAttention("done", "completed", 100)).not.toThrow();
    expect(store.getState().hasAttention("done")).toBe(true);
    expect(() => store.getState().acknowledgeCompletion("done", 100)).not.toThrow();
    expect(store.getState().hasAttention("done")).toBe(false);
    expect(warning).toHaveBeenCalledTimes(2);
  });

  it("无法清空持久化存储时不会抛错", () => {
    const warning = failStorageMethod("removeItem");

    expect(() => store.persist.clearStorage()).not.toThrow();
    expect(warning).toHaveBeenCalled();
  });

  it("浏览器拒绝访问存储时仍保留内存功能", () => {
    const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.spyOn(window, "localStorage", "get").mockImplementation(() => {
      throw new Error("Access denied");
    });

    expect(() => store.getState().markAttention("done", "completed", 100)).not.toThrow();
    expect(store.getState().hasAttention("done")).toBe(true);
    expect(warning).toHaveBeenCalled();
  });
});
