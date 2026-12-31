import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LaunchRecord } from "@/services/historyService";
import type { TerminalStatusInfo } from "@/types";

const panes = {
  findTabReferencingSessionAcrossLayouts: vi.fn(),
  adoptSession: vi.fn(),
  setSessionLeaseReadOnly: vi.fn(),
  currentLayoutId: "l1",
  listLayouts: () => [
    { id: "l1", name: "1", workspaceName: "other", rootPane: { type: "panel", id: "p1", tabs: [] }, activePaneId: "p1" },
    { id: "l2", name: "2", workspaceName: "sub2api", rootPane: { type: "panel", id: "p2", tabs: [] }, activePaneId: "p2" },
  ],
};
const markSessionLive = vi.fn();

vi.mock("@/stores", () => ({
  usePanesStore: { getState: () => panes },
  useTerminalStatusStore: { getState: () => ({ markSessionLive }) },
}));
vi.mock("@/hooks/useFocusTab", () => ({ focusTab: vi.fn() }));
vi.mock("@/lib/feedback", () => ({ toastErr: vi.fn(), toastInfo: vi.fn() }));
vi.mock("@/services/terminalService", () => ({
  terminalService: {
    findLiveSessionForResume: vi.fn(),
    getAdoptionSnapshot: vi.fn(),
    adoptSession: vi.fn(),
    releaseSession: vi.fn(),
  },
}));
vi.mock("@/services/sessionRestoreService", () => ({ sessionRestoreService: { load: vi.fn() } }));
vi.mock("@/services/historyService", () => ({ historyService: { list: vi.fn() } }));

const { terminalService } = await import("@/services/terminalService");
const { sessionRestoreService } = await import("@/services/sessionRestoreService");
const { historyService } = await import("@/services/historyService");
const { focusTab } = await import("@/hooks/useFocusTab");
const {
  adoptMetaFor,
  attachLiveSession,
  indexLaunchRecordsByPty,
  openLiveResumeSession,
  selectTablessSessions,
} = await import("./tablessSessions");

const status = (sessionId: string, state: TerminalStatusInfo["status"], at: number): TerminalStatusInfo => ({
  sessionId, status: state, lastOutputAt: at, updatedAt: at,
});

const record = (pty: string | null, extra: Partial<LaunchRecord> = {}): LaunchRecord => ({
  id: 1, projectId: "ios-1", projectName: "sub2api", projectPath: "/ws/root", launchedAt: "2026-12-03T20:49:38Z",
  ptySessionId: pty, resumeSessionId: "conv", cliTool: "claude", runtimeKind: "local", workspaceName: "sub2api",
  ...extra,
});

beforeEach(() => {
  vi.clearAllMocks();
  panes.findTabReferencingSessionAcrossLayouts.mockReturnValue(null);
  panes.adoptSession.mockReturnValue("tab-new");
  vi.mocked(terminalService.getAdoptionSnapshot).mockResolvedValue({
    claimsSupported: true, complete: true, ownerInstanceId: "me", capturedAtMs: 0, sessions: [], claims: {},
    provenance: {},
  });
  vi.mocked(terminalService.adoptSession).mockResolvedValue(true);
  vi.mocked(sessionRestoreService.load).mockResolvedValue([]);
  vi.mocked(historyService.list).mockResolvedValue([record("pty-phone")]);
});

describe("selectTablessSessions", () => {
  it("keeps live, unreferenced sessions, most recently active first", () => {
    const picked = selectTablessSessions(
      [status("tabbed", "idle", 50), status("dead", "exited", 90), status("old", "idle", 10), status("new", "thinking", 30)],
      new Set(["tabbed"]),
    );
    expect(picked.map((info) => info.sessionId)).toEqual(["new", "old"]);
  });
});

describe("indexLaunchRecordsByPty / adoptMetaFor", () => {
  it("indexes the newest record per PTY and skips unbound ones", () => {
    const map = indexLaunchRecordsByPty([record("a", { id: 2 }), record("a", { id: 1 }), record(null)]);
    expect([...map.keys()]).toEqual(["a"]);
    expect(map.get("a")?.id).toBe(2);
  });

  it("falls back to the launch record for phone-started sessions and refuses incomplete remote runtimes", () => {
    const local = adoptMetaFor(undefined, record("pty-phone"));
    expect(local.runtime.ok).toBe(true);
    expect(local.meta).toMatchObject({ projectPath: "/ws/root", cliTool: "claude", resumeId: "conv", workspaceName: "sub2api" });
    expect(adoptMetaFor(undefined, record("pty", { runtimeKind: "ssh" })).runtime.ok).toBe(false);
  });
});

describe("attachLiveSession", () => {
  it("focuses the existing tab instead of adopting", async () => {
    panes.findTabReferencingSessionAcrossLayouts.mockReturnValue({ tab: { id: "tab-1" } });
    await expect(attachLiveSession("pty-phone")).resolves.toEqual({ kind: "focused", tabId: "tab-1" });
    expect(focusTab).toHaveBeenCalled();
    expect(terminalService.adoptSession).not.toHaveBeenCalled();
  });

  it("adopts a tabless PTY as a new tab using its launch record", async () => {
    await expect(attachLiveSession("pty-phone")).resolves.toEqual({ kind: "adopted", tabId: "tab-new" });
    expect(panes.adoptSession).toHaveBeenCalledWith("pty-phone", expect.objectContaining({
      projectPath: "/ws/root", resumeId: "conv", cliTool: "claude",
    }));
    expect(markSessionLive).toHaveBeenCalledWith("pty-phone");
    expect(panes.setSessionLeaseReadOnly).toHaveBeenCalledWith("pty-phone", false);
    // adoptSession 可能返回别的布局里已有的格子：必须显式聚焦返回的 tab。
    expect(focusTab).toHaveBeenCalledWith("tab-new", expect.objectContaining({ switchAppView: true }));
  });

  it("adopts in the background into the workspace's layout without taking focus", async () => {
    await expect(attachLiveSession("pty-phone", { background: true })).resolves.toEqual({ kind: "adopted", tabId: "tab-new" });
    expect(panes.adoptSession).toHaveBeenCalledWith(
      "pty-phone", expect.objectContaining({ workspaceName: "sub2api" }), { background: true, layoutId: "l2" },
    );
    expect(focusTab).not.toHaveBeenCalled();
  });

  it("does not adopt a session another instance holds", async () => {
    vi.mocked(terminalService.getAdoptionSnapshot).mockResolvedValue({
      claimsSupported: true, complete: true, ownerInstanceId: "me", capturedAtMs: 0, sessions: [],
      claims: { "pty-phone": "other" }, provenance: {},
    });
    await expect(attachLiveSession("pty-phone")).resolves.toEqual({ kind: "claimed" });
    expect(terminalService.adoptSession).not.toHaveBeenCalled();
  });
});

describe("openLiveResumeSession", () => {
  it("opens the running PTY instead of resuming the conversation again", async () => {
    vi.mocked(terminalService.findLiveSessionForResume).mockResolvedValue("pty-phone");
    const onOutcome = vi.fn();
    await expect(openLiveResumeSession("claude", "conv", onOutcome)).resolves.toBe(true);
    expect(terminalService.findLiveSessionForResume).toHaveBeenCalledWith("claude", "conv");
    expect(onOutcome).toHaveBeenCalledWith({ kind: "adopted", tabId: "tab-new" });
  });

  it("lets the caller resume when nothing is running or the lookup fails", async () => {
    vi.mocked(terminalService.findLiveSessionForResume).mockResolvedValue(null);
    await expect(openLiveResumeSession("claude", "conv")).resolves.toBe(false);
    vi.mocked(terminalService.findLiveSessionForResume).mockRejectedValue(new Error("old backend"));
    await expect(openLiveResumeSession("claude", "conv")).resolves.toBe(false);
    await expect(openLiveResumeSession("none", "conv")).resolves.toBe(false);
    await expect(openLiveResumeSession("claude", "  ")).resolves.toBe(false);
  });
});
