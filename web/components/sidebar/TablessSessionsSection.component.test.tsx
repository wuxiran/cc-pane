import "@/i18n";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useTerminalStatusStore } from "@/stores";
import type { LaunchRecord } from "@/services/historyService";
import type { TaskBinding, TerminalStatusInfo } from "@/types";

vi.mock("@/services/runnerService", () => ({
  runnerService: { listActiveInstances: vi.fn(async () => []) },
}));
vi.mock("@/services/taskBindingService", () => ({
  taskBindingService: { query: vi.fn() },
}));
vi.mock("@/services/historyService", () => ({
  historyService: { list: vi.fn() },
}));
vi.mock("@/services/sessionIndexService", () => ({
  sessionIndexService: { lookup: vi.fn(async () => []) },
}));
vi.mock("@/lib/tablessSessions", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/tablessSessions")>()),
  attachLiveSession: vi.fn(async () => ({ kind: "adopted", tabId: "tab-new" })),
  notifyAttachOutcome: vi.fn(),
}));

const { taskBindingService } = await import("@/services/taskBindingService");
const { historyService } = await import("@/services/historyService");
const { attachLiveSession } = await import("@/lib/tablessSessions");
const { default: TablessSessionsSection } = await import("./TablessSessionsSection");

const status = (sessionId: string, state: TerminalStatusInfo["status"]): TerminalStatusInfo => ({
  sessionId, status: state, lastOutputAt: 1, updatedAt: 1,
});
const record = (pty: string, projectName: string): LaunchRecord => ({
  id: 1, projectId: "p", projectName, projectPath: `/ws/${projectName}`, launchedAt: "2026-12-03T23:12:45Z",
  ptySessionId: pty, cliTool: "claude", runtimeKind: "local", workspaceName: projectName,
});

function renderSection(collapsible = false) {
  return render(<TooltipProvider><TablessSessionsSection collapsible={collapsible} /></TooltipProvider>);
}

describe("TablessSessionsSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useTerminalStatusStore.setState({
      statusMap: new Map([
        ["pty-phone", status("pty-phone", "thinking")],
        ["pty-worker", status("pty-worker", "idle")],
      ]),
    });
    vi.mocked(historyService.list).mockResolvedValue([
      record("pty-phone", "phone-project"),
      record("pty-worker", "worker-project"),
    ]);
    // pty-worker 有一条活的 TaskBinding，但没有任何标签在显示它
    vi.mocked(taskBindingService.query).mockImplementation(async (query = {}) => {
      const items = query.status === "running"
        ? [{ id: "b1", title: "b1", role: "task", status: "running", sessionId: "pty-worker" } as TaskBinding]
        : [];
      return { items, total: items.length, hasMore: false };
    });
  });

  it("renders nothing while no live session lacks a tab", async () => {
    useTerminalStatusStore.setState({ statusMap: new Map() });
    renderSection(true);
    await waitFor(() => expect(historyService.list).not.toHaveBeenCalled());
    expect(screen.queryByTestId("tabless-sessions")).not.toBeInTheDocument();
  });

  it("lists a tabless session even when a live task binding points at it", async () => {
    renderSection();
    expect((await screen.findAllByText(/phone-project · Claude/))[0]).toBeVisible();
    expect(screen.getAllByText(/worker-project · Claude/)[0]).toBeVisible();
    expect(screen.getByText(/\(2\)/)).toBeVisible();
    // 显示口径不查任务绑定（那是杀会话保护集的事）
    expect(taskBindingService.query).not.toHaveBeenCalled();
  });

  it("collapsible (Explorer): header with count toggles the list, and a row adopts the session as a tab", async () => {
    renderSection(true);
    const header = await screen.findByRole("button", { name: /\(2\)/ });
    expect(header).toHaveAttribute("aria-expanded", "true");

    fireEvent.click(header);
    expect(header).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText(/phone-project · Claude/)).not.toBeInTheDocument();
    // 收起后计数仍在：用户知道有会话没显示出来
    expect(screen.getByRole("button", { name: /\(2\)/ })).toBeVisible();

    fireEvent.click(header);
    fireEvent.click(screen.getAllByText(/phone-project · Claude/)[0].closest("button")!);
    await waitFor(() => expect(attachLiveSession).toHaveBeenCalledWith(
      "pty-phone",
      { record: expect.objectContaining({ ptySessionId: "pty-phone" }) },
    ));
  });
});
