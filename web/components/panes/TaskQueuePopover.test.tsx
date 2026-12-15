import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TaskQueueSnapshot } from "@/types/taskQueue";

const { taskQueueServiceMock } = vi.hoisted(() => ({
  taskQueueServiceMock: {
    get: vi.fn(),
    stageClipboardImage: vi.fn(),
    addItem: vi.fn(),
    deleteItem: vi.fn(),
    clear: vi.fn(),
    update: vi.fn(),
    retry: vi.fn(),
    subscribe: vi.fn().mockResolvedValue(() => {}),
  },
}));

const host = vi.hoisted(() => ({ listen: vi.fn() }));
vi.mock("@/services/mcpService", () => ({ mcpService: { onOrchestratorStatusChanged: host.listen } }));
vi.mock("@/services/taskQueueService", () => ({ taskQueueService: taskQueueServiceMock }));

import { useTaskQueueStore } from "@/stores/useTaskQueueStore";
import { useTaskQueuePopoverStore } from "@/stores/useTaskQueuePopoverStore";
import TaskQueuePopover from "./TaskQueuePopover";
import { QUEUE_REFRESH_MS } from "./useTaskQueueRefresh";

function snapshot(overrides: Partial<TaskQueueSnapshot> = {}): TaskQueueSnapshot {
  return {
    sessionId: "pty-1",
    paused: false,
    unattended: false,
    unattendedSupported: true,
    state: "running",
    reason: null,
    items: [],
    revision: 1,
    updatedAt: 1,
    ...overrides,
  };
}

const queuedItem = {
  id: "item-1",
  sessionId: "pty-1",
  position: 0,
  text: "next task",
  imageRefs: [],
  state: "queued",
  createdAt: 1,
  lastError: null,
} as TaskQueueSnapshot["items"][number];

const imageClipboard = () =>
  ({
    items: [{ kind: "file", type: "image/png" }],
    getData: vi.fn(() => ""),
  }) as unknown as DataTransfer;

describe("TaskQueuePopover", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    host.listen.mockResolvedValue(() => {});
    taskQueueServiceMock.subscribe.mockResolvedValue(() => {});
    taskQueueServiceMock.get.mockResolvedValue(snapshot());
    taskQueueServiceMock.addItem.mockResolvedValue(snapshot({ revision: 2 }));
    taskQueueServiceMock.update.mockResolvedValue(snapshot({ revision: 2 }));
    taskQueueServiceMock.stageClipboardImage.mockResolvedValue({
      imageRef: "image-1",
      width: 1280,
      height: 720,
    });
    useTaskQueueStore.getState().cleanup();
    useTaskQueueStore.setState({
      snapshots: new Map(),
      loadingSessions: new Set(),
      mutatingSessions: new Set(),
      errors: new Map(),
    });
  });

  afterEach(() => { vi.useRealTimers(); });

  async function openPopover() {
    const user = userEvent.setup();
    render(<TaskQueuePopover sessionId="pty-1" />);
    // 空队列时状态栏不露图标，入口在终端右键菜单 → 走打开请求通道
    act(() => useTaskQueuePopoverStore.getState().request("pty-1"));
    return user;
  }

  it("adds a multiline draft with Enter while Shift+Enter stays in the editor", async () => {
    const user = await openPopover();
    const input = await screen.findByRole("textbox", { name: /新任务|New task/i });

    await user.type(input, "first{shift>}{enter}{/shift}second");
    expect(input).toHaveValue("first\nsecond");
    await user.type(input, "{enter}");

    expect(taskQueueServiceMock.addItem).toHaveBeenCalledWith("pty-1", {
      text: "first\nsecond",
      imageRefs: [],
    });
  });

  it("sends a pause update (not a clear) for a queue with items", async () => {
    taskQueueServiceMock.get.mockResolvedValue(snapshot({ items: [queuedItem] }));
    const user = await openPopover();

    await user.click(await screen.findByRole("button", { name: /暂停|Pause/i }));
    expect(taskQueueServiceMock.update).toHaveBeenCalledWith("pty-1", { paused: true });
    expect(taskQueueServiceMock.clear).not.toHaveBeenCalled();
  });

  it("requires an explicit confirmation before enabling unattended mode", async () => {
    const user = await openPopover();
    const toggle = await screen.findByRole("switch", { name: /无人值守|Unattended/i });

    await user.click(toggle);
    expect(taskQueueServiceMock.update).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog")).toHaveTextContent(
      "无人值守会允许 Claude 在无需逐次确认的情况下使用工具。仅在你信任当前任务和工作区时开启。",
    );

    await user.click(screen.getByRole("button", { name: /确认启用|Enable unattended/i }));
    expect(taskQueueServiceMock.update).toHaveBeenCalledWith("pty-1", { unattended: true });
  });

  it("explains why unattended mode is unavailable even without a backend reason", async () => {
    taskQueueServiceMock.get.mockResolvedValue(snapshot({ unattendedSupported: false }));
    await openPopover();

    expect(await screen.findByText("此 CLI 不支持无人值守审批。")).toBeInTheDocument();
  });

  it("stages an image paste as an opaque reference", async () => {
    const user = await openPopover();
    const input = await screen.findByRole("textbox", { name: /新任务|New task/i });
    const clipboardData = imageClipboard();

    fireEvent.paste(input, { clipboardData });
    await waitFor(() => expect(taskQueueServiceMock.stageClipboardImage).toHaveBeenCalledWith("pty-1"));
    expect(await screen.findByText("1280 x 720")).toBeInTheDocument();

    await user.type(input, "compare{enter}");
    expect(taskQueueServiceMock.addItem).toHaveBeenCalledWith("pty-1", {
      text: "compare",
      imageRefs: ["image-1"],
    });
  });

  it("rejects an eleventh image before staging it", async () => {
    let imageNumber = 0;
    taskQueueServiceMock.stageClipboardImage.mockImplementation(async () => {
      imageNumber += 1;
      return { imageRef: `image-${imageNumber}`, width: 100, height: 100 };
    });
    await openPopover();
    const input = await screen.findByRole("textbox", { name: /新任务|New task/i });
    const clipboardData = imageClipboard();

    for (let index = 1; index <= 10; index += 1) {
      fireEvent.paste(input, { clipboardData });
      await waitFor(() => {
        expect(taskQueueServiceMock.stageClipboardImage).toHaveBeenCalledTimes(index);
      });
    }
    fireEvent.paste(input, { clipboardData });

    expect(taskQueueServiceMock.stageClipboardImage).toHaveBeenCalledTimes(10);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "每个任务最多添加 10 张图片。",
    );
  });

  it("hides the status-bar icon while the queue is empty and registers as openable", async () => {
    render(<TaskQueuePopover sessionId="pty-1" />);
    await waitFor(() => expect(taskQueueServiceMock.get).toHaveBeenCalled());
    expect(screen.queryByRole("button", { name: /任务队列|Task queue/i })).toBeNull();
    expect(useTaskQueuePopoverStore.getState().mounted.has("pty-1")).toBe(true);
  });

  it("shows the status-bar icon once tasks are queued", async () => {
    taskQueueServiceMock.get.mockResolvedValue(snapshot({ items: [queuedItem] }));
    render(<TaskQueuePopover sessionId="pty-1" />);
    expect(await screen.findByRole("button", { name: /任务队列|Task queue/i })).toBeInTheDocument();
  });

  it("drops the stale last item when a host becomes ready without a final event", async () => {
    taskQueueServiceMock.get.mockResolvedValueOnce(snapshot({ items: [queuedItem] }))
      .mockResolvedValue(snapshot({ revision: 2 }));
    render(<TaskQueuePopover sessionId="pty-1" />);
    expect(await screen.findByRole("button", { name: /任务队列|Task queue/i })).toBeInTheDocument();
    const listener = host.listen.mock.calls[0][0];
    act(() => listener({ lifecycle: "binding" }));
    expect(taskQueueServiceMock.get).toHaveBeenCalledTimes(1);
    act(() => listener({ lifecycle: "ready", host: "daemon", epoch: 9 }));
    await waitFor(() => expect(screen.queryByRole("button", { name: /任务队列|Task queue/i })).toBeNull());
    expect(useTaskQueueStore.getState().snapshots.get("pty-1")?.revision).toBe(2);
    expect(taskQueueServiceMock.retry).not.toHaveBeenCalled();
  });

  it("refreshes an empty queue on reconnect, then removes listeners on unmount", async () => {
    const stop = vi.fn();
    host.listen.mockResolvedValue(stop);
    const { unmount } = render(<TaskQueuePopover sessionId="pty-1" />);
    await waitFor(() => expect(useTaskQueueStore.getState().snapshots.has("pty-1")).toBe(true));
    taskQueueServiceMock.get.mockResolvedValue(snapshot({ revision: 2, items: [queuedItem] }));
    act(() => { window.dispatchEvent(new Event("online")); });
    expect(await screen.findByRole("button", { name: /任务队列|Task queue/i })).toBeInTheDocument();
    unmount();
    expect(stop).toHaveBeenCalledOnce();
    act(() => { window.dispatchEvent(new Event("online")); });
    expect(taskQueueServiceMock.get).toHaveBeenCalledTimes(2);
  });

  it("repairs a silent control disconnect without polling empty closed queues", async () => {
    vi.useFakeTimers();
    taskQueueServiceMock.get.mockResolvedValueOnce(snapshot({ items: [queuedItem] }))
      .mockResolvedValue(snapshot({ revision: 2 }));
    await act(async () => { render(<TaskQueuePopover sessionId="pty-1" />); });
    await act(async () => { await vi.advanceTimersByTimeAsync(QUEUE_REFRESH_MS); });
    expect(useTaskQueueStore.getState().snapshots.get("pty-1")?.items).toEqual([]);
    await act(async () => { await vi.advanceTimersByTimeAsync(QUEUE_REFRESH_MS * 2); });
    expect(taskQueueServiceMock.get).toHaveBeenCalledTimes(2);
  });

  it("coalesces a reconnect during a read and ignores a stale reply after a newer push", async () => {
    let finish!: (value: TaskQueueSnapshot) => void;
    taskQueueServiceMock.get.mockResolvedValueOnce(snapshot({ revision: 2, items: [queuedItem] }))
      .mockReturnValueOnce(new Promise<TaskQueueSnapshot>((resolve) => { finish = resolve; }))
      .mockResolvedValue(snapshot({ revision: 3, items: [queuedItem] }));
    render(<TaskQueuePopover sessionId="pty-1" />);
    await screen.findByRole("button", { name: /任务队列|Task queue/i });
    act(() => {
      window.dispatchEvent(new Event("online"));
      window.dispatchEvent(new Event("focus"));
      window.dispatchEvent(new Event("online"));
    });
    await waitFor(() => expect(taskQueueServiceMock.get).toHaveBeenCalledTimes(2));
    await act(async () => {
      useTaskQueueStore.getState().applySnapshot(snapshot({ revision: 4 }));
      finish(snapshot({ revision: 3, items: [queuedItem] }));
    });
    expect(taskQueueServiceMock.get).toHaveBeenCalledTimes(3);
    expect(useTaskQueueStore.getState().snapshots.get("pty-1")?.revision).toBe(4);
    expect(screen.queryByRole("button", { name: /任务队列|Task queue/i })).toBeNull();
  });

  it("keeps the ownership warning visible and never enables unattended mode while blocked", async () => {
    taskQueueServiceMock.get.mockResolvedValue(snapshot({
      items: [queuedItem], state: "actionRequired", reason: "automaticWriteUnavailable",
    }));
    await openPopover();
    expect(await screen.findByText(/自动写入终端当前不可用|Automatic terminal input is unavailable/i)).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: /无人值守|Unattended/i })).toBeDisabled();
    expect(taskQueueServiceMock.update).not.toHaveBeenCalled();
  });

  it("still allows the user to turn unattended mode off after losing write authority", async () => {
    taskQueueServiceMock.get.mockResolvedValue(snapshot({
      unattended: true, unattendedSupported: false, state: "actionRequired", reason: "sessionClaimLost",
    }));
    const user = await openPopover();
    await user.click(await screen.findByRole("switch", { name: /无人值守|Unattended/i }));
    expect(taskQueueServiceMock.update).toHaveBeenCalledWith("pty-1", { unattended: false });
  });

  it("rechecks the snapshot when opened and keeps the draft through ownership changes", async () => {
    const user = userEvent.setup();
    render(<TaskQueuePopover sessionId="pty-1" />);
    await waitFor(() => expect(useTaskQueueStore.getState().snapshots.has("pty-1")).toBe(true));
    taskQueueServiceMock.get.mockResolvedValue(snapshot({ revision: 2, items: [queuedItem] }));
    act(() => useTaskQueuePopoverStore.getState().request("pty-1"));
    expect(await screen.findByText("next task")).toBeInTheDocument();
    const input = screen.getByRole("textbox", { name: /新任务|New task/i });
    await user.type(input, "unsent");
    taskQueueServiceMock.get.mockResolvedValue(snapshot({ revision: 3, reason: "sessionClaimLost" }));
    act(() => {
      window.dispatchEvent(new CustomEvent("cc-panes:terminal-claim-lost", { detail: { sessionId: "pty-1" } }));
    });
    expect(await screen.findByText(/已失去终端写入权|Terminal write ownership was lost/i)).toBeInTheDocument();
    expect(input).toHaveValue("unsent");
    expect(screen.queryByText("next task")).toBeNull();
  });
});
