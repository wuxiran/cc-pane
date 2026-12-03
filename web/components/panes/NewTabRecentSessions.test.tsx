import "@/i18n";
import "@/i18n/newTabPageResources";
import i18n from "i18next";
import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import NewTabRecentSessions, { projectScopePaths } from "./NewTabRecentSessions";
import { useWorkspacesStore } from "@/stores";
import { sessionIndexService } from "@/services/sessionIndexService";
import { agentChatService } from "@/services/agentChatService";
import { useDialogStore } from "@/stores/useDialogStore";
import { useRecentSessionPrefsStore } from "@/stores/useRecentSessionPrefsStore";
import type { SessionIndexEntry } from "@/types/sessionIndex";

vi.mock("@/services/sessionIndexService", () => ({
  sessionIndexService: { list: vi.fn(), refresh: vi.fn(), checkCodexRollout: vi.fn() },
}));
vi.mock("@/services/agentChatService", () => ({ agentChatService: { listHistory: vi.fn() } }));

const entry = (sessionId: string, cwd: string, firstPrompt: string, mtimeMs: number): SessionIndexEntry => ({
  sessionId, cliTool: "claude", filePath: `/t/${sessionId}.jsonl`, cwd, projectPathNorm: cwd,
  projectName: cwd.split("/").pop() ?? "", workspaceName: null, firstPrompt, lastSummary: "", messageCount: 3,
  mtimeMs, size: 10, source: "local", wslDistro: null, updatedAt: new Date(mtimeMs).toISOString(),
});

beforeEach(async () => {
  await i18n.changeLanguage("en");
  vi.clearAllMocks();
  useDialogStore.setState({ pendingLaunch: null });
  useRecentSessionPrefsStore.setState({ pinned: [], hidden: [], titles: {} });
  useWorkspacesStore.setState({ workspaces: [] });
  vi.mocked(sessionIndexService.list).mockResolvedValue([
    entry("s-mine", "/tmp/proj", "fix the login bug", 2_000),
    entry("s-other", "/tmp/elsewhere", "write release notes", 3_000),
  ]);
  vi.mocked(sessionIndexService.refresh).mockResolvedValue(undefined as never);
  vi.mocked(agentChatService.listHistory).mockResolvedValue([]);
});

describe("NewTabRecentSessions", () => {
  it("lists this project's sessions first and can widen to all", async () => {
    render(<NewTabRecentSessions projectPath="/tmp/proj" layoutId="layout" />);
    expect(await screen.findByRole("button", { name: "fix the login bug" })).toBeVisible();
    expect(screen.queryByRole("button", { name: "write release notes" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "All" }));
    expect(screen.getByRole("button", { name: "write release notes" })).toBeVisible();
  });

  it("resumes a terminal session through the pending-launch channel in this layout", async () => {
    render(<NewTabRecentSessions projectPath="/tmp/proj" layoutId="layout" />);
    fireEvent.click(await screen.findByRole("button", { name: "fix the login bug" }));
    expect(useDialogStore.getState().pendingLaunch).toMatchObject({
      path: "/tmp/proj", cliTool: "claude", resumeId: "s-mine", targetLayoutId: "layout",
    });
  });

  it("falls back to all sessions when the project has none, and renders nothing without history", async () => {
    const { unmount } = render(<NewTabRecentSessions projectPath="/tmp/fresh" layoutId="layout" />);
    expect(await screen.findByRole("button", { name: "write release notes" })).toBeVisible();
    expect(screen.queryByRole("button", { name: "This project" })).toBeNull();
    unmount();
    vi.mocked(sessionIndexService.list).mockResolvedValue([]);
    const { container } = render(<NewTabRecentSessions projectPath="/tmp/fresh" layoutId="layout" />);
    await Promise.resolve();
    expect(container).toBeEmptyDOMElement();
  });
  it("counts conversations started at the workspace root as the project's own", async () => {
    useWorkspacesStore.setState({
      workspaces: [{ path: "/tmp/ws-root", projects: [{ path: "/tmp/proj" }] }] as never,
    });
    vi.mocked(sessionIndexService.list).mockResolvedValue([
      entry("s-root", "/tmp/ws-root", "tune group priority", 4_000),
      entry("s-other", "/tmp/elsewhere", "write release notes", 3_000),
    ]);
    render(<NewTabRecentSessions projectPath="/tmp/proj" layoutId="layout" />);
    expect(await screen.findByRole("button", { name: "tune group priority" })).toBeVisible();
    expect(screen.queryByRole("button", { name: "write release notes" })).toBeNull();
  });

  it("scopes a project to its workspace root, and a workspace root to its projects", () => {
    const workspaces = [{ path: "/w", projects: [{ path: "/repo/a" }, { path: "/repo/b" }] }] as never;
    expect(projectScopePaths("/repo/a", workspaces)).toEqual(["/repo/a", "/w"]);
    expect(projectScopePaths("/w", workspaces)).toEqual(["/w", "/repo/a", "/repo/b"]);
    expect(projectScopePaths("/other", workspaces)).toEqual(["/other"]);
  });
});
