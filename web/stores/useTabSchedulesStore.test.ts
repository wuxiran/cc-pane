import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { listen } from "@tauri-apps/api/event";
import { useTabSchedules } from "@/hooks/useTabSchedules";
import { mockTauriInvoke, resetTauriInvoke } from "@/test/utils/mockTauriInvoke";
import { makeTabSchedule } from "@/test/utils/tabSchedule";
import type { TabSchedule } from "@/types/tabSchedule";
import { activeTabSchedules, nextTabRun, useTabSchedulesStore } from "./useTabSchedulesStore";

const ids = () => useTabSchedulesStore.getState().schedules.map((item) => item.id);

beforeEach(() => {
  resetTauriInvoke();
  vi.mocked(listen).mockReset().mockResolvedValue(() => {});
  useTabSchedulesStore.setState({ schedules: [] });
});

describe("useTabSchedulesStore", () => {
  it("启动拉一次，收到 tab-schedules-changed 再拉", async () => {
    let rows = [makeTabSchedule({ id: "a" })];
    mockTauriInvoke({ tab_schedule_list: () => rows });
    const { unmount } = renderHook(() => useTabSchedules());
    await waitFor(() => expect(ids()).toEqual(["a"]));

    rows = [makeTabSchedule({ id: "a" }), makeTabSchedule({ id: "b" })];
    const changed = vi.mocked(listen).mock.calls.find(([event]) => event === "tab-schedules-changed")![1];
    act(() => changed({ payload: null } as never));
    await waitFor(() => expect(ids()).toEqual(["a", "b"]));
    unmount();
  });

  it("拉取途中又有改动：结束后再拉一次，不停在旧结果上", async () => {
    const resolvers: ((rows: TabSchedule[]) => void)[] = [];
    mockTauriInvoke({ tab_schedule_list: () => new Promise<TabSchedule[]>((resolve) => resolvers.push(resolve)) });
    const first = useTabSchedulesStore.getState().refresh();
    const second = useTabSchedulesStore.getState().refresh();
    expect(resolvers).toHaveLength(1);
    resolvers[0]([makeTabSchedule({ id: "stale" })]);
    await waitFor(() => expect(resolvers).toHaveLength(2));
    resolvers[1]([makeTabSchedule({ id: "fresh" })]);
    await Promise.all([first, second]);
    expect(ids()).toEqual(["fresh"]);
  });

  it("拉取失败保留原列表，之后还能再拉", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    useTabSchedulesStore.setState({ schedules: [makeTabSchedule({ id: "kept" })] });
    mockTauriInvoke({});
    await useTabSchedulesStore.getState().refresh();
    expect(ids()).toEqual(["kept"]);
    mockTauriInvoke({ tab_schedule_list: [makeTabSchedule({ id: "new" })] });
    await useTabSchedulesStore.getState().refresh();
    expect(ids()).toEqual(["new"]);
    error.mockRestore();
  });

  it("active 只算本标签还会触发的；下次时间取最近的", () => {
    const list = [
      makeTabSchedule({ id: "late", nextRunAt: "2026-12-30T12:00:00.000Z" }),
      makeTabSchedule({ id: "soon", nextRunAt: "2026-12-30T09:00:00.000Z" }),
      makeTabSchedule({ id: "paused", active: false, nextRunAt: "2026-12-30T08:00:00.000Z" }),
      makeTabSchedule({ id: "other", tabId: "tab-2" }),
    ];
    expect(activeTabSchedules("tab-1", list).map((item) => item.id)).toEqual(["late", "soon"]);
    expect(nextTabRun(list)).toBe("2026-12-30T09:00:00.000Z");
  });
});
