// B2-11 注意标记测试。
import { describe, it, expect, beforeEach } from "vitest";
import { useTabAttentionStore } from "./useTabAttentionStore";

beforeEach(() => {
  useTabAttentionStore.setState({ entries: {} });
});

describe("注意标记", () => {
  it("标记后可查", () => {
    useTabAttentionStore.getState().markAttention("t1", "completed");
    expect(useTabAttentionStore.getState().hasAttention("t1")).toBe(true);
  });

  it("标签销毁时可以清除标记", () => {
    const store = useTabAttentionStore.getState();
    store.markAttention("t1", "completed");
    store.clearAttention("t1");
    expect(useTabAttentionStore.getState().hasAttention("t1")).toBe(false);
  });

  it("**高优先级不被低优先级覆盖**：出错后又完成，红点仍是出错", () => {
    const store = useTabAttentionStore.getState();
    store.markAttention("t1", "error");
    store.markAttention("t1", "completed");
    expect(useTabAttentionStore.getState().getAttention("t1")?.reason).toBe("error");
  });

  it("低优先级可被高优先级升级", () => {
    const store = useTabAttentionStore.getState();
    store.markAttention("t1", "completed");
    store.markAttention("t1", "error");
    expect(useTabAttentionStore.getState().getAttention("t1")?.reason).toBe("error");
  });

  it("同 reason 重复标记不写状态（防高频刷新）", () => {
    const store = useTabAttentionStore.getState();
    store.markAttention("t1", "waiting-input");
    const snapshot = useTabAttentionStore.getState().entries;
    store.markAttention("t1", "waiting-input");
    expect(useTabAttentionStore.getState().entries).toBe(snapshot);
  });

  it("clearAttention 幂等", () => {
    const snapshot = useTabAttentionStore.getState().entries;
    useTabAttentionStore.getState().clearAttention("nobody");
    expect(useTabAttentionStore.getState().entries).toBe(snapshot);
  });

  it("显式确认指定的完成事件", () => {
    const store = useTabAttentionStore.getState();
    store.markAttention("t1", "completed", 100);
    store.acknowledgeCompletion("t1", 100);
    expect(store.hasAttention("t1")).toBe(false);
  });

  it("新的完成事件更新时间，过期确认不能清除它", () => {
    const store = useTabAttentionStore.getState();
    store.markAttention("t1", "completed", 100);
    store.markAttention("t1", "completed", 200);
    store.acknowledgeCompletion("t1", 100);
    expect(store.getAttention("t1")).toEqual({ reason: "completed", at: 200 });
  });

  it("重复或更早的完成事件不刷新状态", () => {
    const store = useTabAttentionStore.getState();
    store.markAttention("t1", "completed", 200);
    const snapshot = useTabAttentionStore.getState().entries;
    store.markAttention("t1", "completed", 200);
    store.markAttention("t1", "completed", 100);
    expect(useTabAttentionStore.getState().entries).toBe(snapshot);
  });

  it.each(["error", "waiting-input"] as const)("完成确认不能清除升级后的 %s 标记", (reason) => {
    const store = useTabAttentionStore.getState();
    store.markAttention("t1", "completed", 100);
    store.markAttention("t1", reason, 200);
    store.acknowledgeCompletion("t1", 100);
    expect(store.getAttention("t1")).toEqual({ reason, at: 200 });
  });

  it("重复确认和确认不存在的标签不刷新状态", () => {
    const store = useTabAttentionStore.getState();
    store.markAttention("t1", "completed", 100);
    store.acknowledgeCompletion("t1", 100);
    const snapshot = useTabAttentionStore.getState().entries;
    store.acknowledgeCompletion("t1", 100);
    store.acknowledgeCompletion("missing", 100);
    expect(useTabAttentionStore.getState().entries).toBe(snapshot);
  });
});
