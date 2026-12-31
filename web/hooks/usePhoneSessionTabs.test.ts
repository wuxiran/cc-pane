import { renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LaunchRecord } from "@/services/historyService";
import type { TerminalStatusInfo } from "@/types";

const { attach, list, collect, toast, focus } = vi.hoisted(() => ({
  attach: vi.fn(), list: vi.fn(), collect: vi.fn(), toast: vi.fn(), focus: vi.fn(),
}));
vi.mock("@/lib/tablessSessions", async (original) => ({
  ...(await original<typeof import("@/lib/tablessSessions")>()),
  attachLiveSession: attach,
}));
vi.mock("@/services/historyService", () => ({ historyService: { list } }));
vi.mock("@/hooks/sessionReferenceCollector", () => ({ collectReferencedSessionIdsAcrossSources: collect }));
vi.mock("@/services/runtime", async (original) => ({
  ...(await original<typeof import("@/services/runtime")>()),
  isTauriRuntime: () => true,
}));
vi.mock("@/lib/feedback", () => ({ toastInfo: toast, toastErr: vi.fn() }));
vi.mock("@/hooks/useFocusTab", () => ({ focusTab: focus }));

import { useTerminalStatusStore } from "@/stores";
import { isPhoneLaunch, openPhoneSessionTabs, usePhoneSessionTabs } from "./usePhoneSessionTabs";

const record = (pty: string, projectId: string): LaunchRecord => ({
  id: 1, projectId, projectName: "proj", projectPath: "/p", launchedAt: "2026-12-31T00:00:00Z",
  ptySessionId: pty, workspaceName: "ws",
});
const live = (...ids: string[]) => useTerminalStatusStore.setState({
  statusMap: new Map(ids.map((sessionId) => [sessionId, {
    sessionId, status: "idle", lastOutputAt: 1, updatedAt: 1,
  } as TerminalStatusInfo])),
});

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  collect.mockResolvedValue(new Set());
  attach.mockResolvedValue({ kind: "adopted", tabId: "tab-1" });
});

describe("openPhoneSessionTabs", () => {
  it("opens only untabbed sessions the phone launched, in the background", async () => {
    live("phone", "tabbed", "agent");
    collect.mockResolvedValue(new Set(["tabbed"]));
    list.mockResolvedValue([record("phone", "ios-a"), record("tabbed", "ios-b"), record("agent", "orch-c")]);
    await expect(openPhoneSessionTabs()).resolves.toBe(false);
    expect(attach.mock.calls.map(([id]) => id)).toEqual(["phone"]);
    expect(attach.mock.calls[0][1]).toMatchObject({ background: true });
    expect(focus).not.toHaveBeenCalled();
    expect(toast).toHaveBeenCalledTimes(1);
    toast.mock.calls[0][1].action.onClick();
    expect(focus).toHaveBeenCalledWith("tab-1", expect.anything());
  });

  it("opens each session once, even if it loses its tab later", async () => {
    live("phone");
    list.mockResolvedValue([record("phone", "ios-a")]);
    await openPhoneSessionTabs();
    await openPhoneSessionTabs();
    expect(attach).toHaveBeenCalledTimes(1);
  });

  it("asks for another look when the record is missing or the session is claimed", async () => {
    live("phone");
    list.mockResolvedValue([]);
    await expect(openPhoneSessionTabs()).resolves.toBe(true);
    list.mockResolvedValue([record("phone", "ios-a")]);
    attach.mockResolvedValueOnce({ kind: "claimed" });
    await expect(openPhoneSessionTabs()).resolves.toBe(true);
    await expect(openPhoneSessionTabs()).resolves.toBe(false);
    expect(attach).toHaveBeenCalledTimes(2);
  });

  it("recognises phone launches by their launch id", () => {
    expect(isPhoneLaunch(record("a", "ios-1"))).toBe(true);
    expect(isPhoneLaunch(record("a", "launch-1"))).toBe(false);
    expect(isPhoneLaunch(undefined)).toBe(false);
  });
});

describe("usePhoneSessionTabs", () => {
  it("picks up a phone session whose launch record arrives late", async () => {
    live("phone");
    list.mockResolvedValueOnce([]).mockResolvedValue([record("phone", "ios-a")]);
    const { unmount } = renderHook(() => usePhoneSessionTabs());
    await waitFor(() => expect(attach).toHaveBeenCalledTimes(1), { timeout: 4_000 });
    unmount();
  });
});
