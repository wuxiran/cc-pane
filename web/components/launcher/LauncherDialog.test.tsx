import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useDialogStore } from "@/stores/useDialogStore";
import { prepareLocalSessionCwd } from "@/services/localLaunchService";
import { toastErr } from "@/lib/feedback";
import LauncherDialog from "./LauncherDialog";
import type { LauncherDraft, LauncherProjectSource } from "./launcherModel";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import type { PaneNode } from "@/types";

vi.mock("@/services/localLaunchService", () => ({ prepareLocalSessionCwd: vi.fn() }));
vi.mock("@/lib/feedback", () => ({ toastErr: vi.fn() }));
vi.mock("./LauncherProjectPicker", () => ({ default: ({ onChange }: { onChange: (source: LauncherProjectSource) => void }) =>
  <button onClick={() => onChange({ kind: "manual", path: "/repo" })}>Choose project</button> }));
vi.mock("./LauncherWorktreeRow", () => ({ default: ({ onChange }: { onChange: (patch: Partial<LauncherDraft>) => void }) =>
  <button onClick={() => onChange({ worktree: { enabled: true, branch: "cc/task", baseRef: "refs/heads/main" } })}>Configure worktree</button> }));
vi.mock("./LauncherCliRow", () => ({ default: () => null }));
vi.mock("./LauncherScenarioRow", () => ({ default: () => null }));
vi.mock("./LauncherChips", () => ({ default: () => null }));
vi.mock("./LauncherInjectionRow", () => ({ default: () => null }));
vi.mock("./LauncherLayoutRow", () => ({ default: () => null }));
vi.mock("./LauncherArgsPreviewView", () => ({ default: () => null }));

beforeEach(() => {
  vi.clearAllMocks();
  useDialogStore.setState({ pendingLaunch: null, launcherOpen: true, launcherContext: null });
  const rootPane: PaneNode = { type: "panel", id: "panel", activeTabId: "agent", tabs: [{
    id: "agent", title: "Claude", contentType: "terminal", projectId: "project", projectPath: "/repo",
    sessionId: "pty", cliTool: "claude",
  }] };
  usePanesStore.setState({ rootPane, currentLayoutId: "layout", layouts: [{
    id: "layout", name: "layout", rootPane, activePaneId: "panel", kind: "normal",
  }] });
  useTerminalStatusStore.setState({ statusMap: new Map() });
});
async function setup() {
  render(<LauncherDialog />);
  await userEvent.click(screen.getByRole("button", { name: "Choose project" }));
  // worktree 设置收在「高级」里
  await userEvent.click(screen.getByRole("button", { name: /高级/ }));
  await userEvent.click(screen.getByRole("button", { name: "Configure worktree" }));
}

describe("CLI configured launch", () => {
  it("shows a non-blocking shared cwd warning and opens existing worktree settings", async () => {
    render(<LauncherDialog />);
    await userEvent.click(screen.getByRole("button", { name: "Choose project" }));
    expect(screen.getByRole("status")).toHaveTextContent("已有 1 个终端型 AI 会话");
    expect(screen.queryByRole("button", { name: "Configure worktree" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "启动" })).toBeEnabled();
    await userEvent.click(screen.getByRole("button", { name: "配置隔离环境" }));
    expect(useDialogStore.getState().pendingLaunch).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Configure worktree" }));
    expect(screen.queryByRole("button", { name: "配置隔离环境" })).not.toBeInTheDocument();
  });
  it("allows launching in the original directory without changing the draft", async () => {
    vi.mocked(prepareLocalSessionCwd).mockResolvedValue("/repo");
    render(<LauncherDialog />);
    await userEvent.click(screen.getByRole("button", { name: "Choose project" }));
    await userEvent.click(screen.getByRole("button", { name: "启动" }));
    await waitFor(() => expect(useDialogStore.getState().pendingLaunch?.path).toBe("/repo"));
    expect(prepareLocalSessionCwd).toHaveBeenCalledWith("/repo", undefined);
  });
  it("waits for worktree creation, locks the draft, and dispatches the actual cwd once", async () => {
    let finish!: (path: string) => void;
    vi.mocked(prepareLocalSessionCwd).mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    await setup();
    await userEvent.click(screen.getByRole("button", { name: "启动" }));
    expect(useDialogStore.getState().pendingLaunch).toBeNull();
    expect(screen.getByRole("button", { name: "Choose project" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "取消" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "启动中…" }));
    expect(prepareLocalSessionCwd).toHaveBeenCalledExactlyOnceWith("/repo", {
      enabled: true, branch: "cc/task", baseRef: "refs/heads/main",
    });
    await act(async () => finish("/repo-worktrees/cc-task"));
    await waitFor(() => expect(useDialogStore.getState().pendingLaunch?.path).toBe("/repo-worktrees/cc-task"));
    expect(useDialogStore.getState().pendingLaunch?.launchCwd).toBe("/repo-worktrees/cc-task");
    expect(useDialogStore.getState().launcherOpen).toBe(false);
  });
  it("keeps the configuration after creation fails and dispatches no source-directory launch", async () => {
    vi.mocked(prepareLocalSessionCwd).mockRejectedValue(new Error("invalid base"));
    await setup();
    await userEvent.click(screen.getByRole("button", { name: "启动" }));
    await waitFor(() => expect(toastErr).toHaveBeenCalled());
    expect(useDialogStore.getState().pendingLaunch).toBeNull();
    expect(useDialogStore.getState().launcherOpen).toBe(true);
    expect(screen.getByRole("button", { name: "启动" })).toBeEnabled();
  });
});
