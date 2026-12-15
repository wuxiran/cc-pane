import i18n from "@/i18n";
import type sidebar from "@/i18n/locales/en/sidebar.json";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "@/components/ui/toast";
import { useDevicesStore } from "@/stores/useDevicesStore";
import type { DeviceSnapshot, DeviceSummary } from "@/types/device";
import type { PendingDeviceApproval } from "@/services/deviceService";
import DeviceCard from "./DeviceCard";

const ipc = vi.hoisted(() => vi.fn());
vi.mock("@/services/apiClient", async (original) => ({
  ...await original<typeof import("@/services/apiClient")>(),
  invokeOrApi: ipc,
}));
vi.mock("@/components/ui/toast", () => ({ toast: { success: vi.fn(), warning: vi.fn() } }));

const device: DeviceSummary = {
  id: "paired", name: "Office", targetLabel: "fixture-host", createdAt: "", hasToken: true,
  connection: { kind: "direct", baseUrl: "http://127.0.0.1:1" },
};
const snapshot: DeviceSnapshot = {
  deviceId: device.id, online: true, error: null, errorKind: null,
  info: null, workspaces: [], sessions: [], launches: [], environment: null,
};
const ticket = {
  workflowId: "wf-1", stageIndex: 2, stageKey: "verify", approvalId: "fixture-ticket",
  workflowUpdatedAt: "2026-01-01T00:00:00.123456789Z",
};

function pending(): PendingDeviceApproval {
  return { ...ticket, title: "Check the release", taskCount: 3, expiresAtMs: Date.now() + 120_000 };
}

function card(target = device) {
  return <DeviceCard device={target} localVersion={null}
    onRefresh={vi.fn()} onDeploy={vi.fn()} onUpdateToken={vi.fn()} onRemove={vi.fn()} />;
}

const t = (key: keyof typeof sidebar.devices.approvals) => String(i18n.t(`sidebar:devices.approvals.${key}`));
const load = () => within(screen.getByRole("region", { name: t("heading") })).getAllByRole("button")[0];
const confirm = () => screen.getByRole("button", { name: t("confirm") });
const writes = () => ipc.mock.calls.filter(([command]) => command === "device_approve_stage");

async function review() {
  const user = userEvent.setup();
  render(card());
  ipc.mockResolvedValueOnce([pending()]);
  await user.click(load());
  await user.click(await screen.findByText("Check the release"));
  return user;
}

describe("paired workflow approvals", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    ipc.mockReset();
    useDevicesStore.setState({ snapshots: { [device.id]: snapshot } });
  });
  afterEach(() => { vi.useRealTimers(); });

  it("only reads on demand for paired devices, shows the exact target and cancels without approval", async () => {
    const user = userEvent.setup();
    const view = render(card({ ...device, hasToken: false }));
    expect(screen.queryByText(t("heading"))).toBeNull();
    view.rerender(card());
    expect(ipc).not.toHaveBeenCalled();
    ipc.mockResolvedValueOnce([pending()]);
    await user.click(load());
    expect(ipc).toHaveBeenCalledWith("device_pending_approvals", { id: "paired" }, expect.any(Function));
    await user.click(await screen.findByText("Check the release"));
    const dialog = screen.getByRole("dialog");
    for (const text of ["Office", "fixture-host", "wf-1", "verify", t("warning")]) {
      expect(dialog).toHaveTextContent(text);
    }
    expect(dialog).not.toHaveTextContent(ticket.approvalId);
    expect(confirm()).not.toHaveFocus();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(writes()).toHaveLength(0);
  });

  it.each([true, false])("requires a separate confirmation, submits the exact ticket once, and refreshes (changed=%s)", async (changed) => {
    await review();
    expect(writes()).toHaveLength(0);
    let resolve!: () => void;
    ipc.mockImplementationOnce(() => new Promise((done) => { resolve = () => done({ changed }); }));
    ipc.mockResolvedValueOnce([]);
    const button = confirm();
    fireEvent.click(button);
    fireEvent.click(button);
    expect(writes()).toHaveLength(1);
    expect(writes()[0][1]).toEqual({ id: "paired", confirmed: true, request: ticket });
    await act(async () => { resolve(); });
    expect(await screen.findByText(t("empty"))).toBeVisible();
    expect(toast.success).toHaveBeenCalledWith(t(changed ? "approved" : "alreadyApproved"));
    expect(ipc.mock.calls.map(([name]) => name)).toEqual([
      "device_pending_approvals", "device_approve_stage", "device_pending_approvals",
    ]);
  });

  it("checks expiry again on confirmation after sleep", async () => {
    await review();
    vi.useFakeTimers();
    vi.setSystemTime(Date.now() + 121_000);
    fireEvent.click(confirm());
    expect(screen.getByRole("alert")).toHaveTextContent(t("stale"));
    expect(writes()).toHaveLength(0);
  });

  it("expires a displayed ticket even if the confirmation dialog remains open", async () => {
    vi.useFakeTimers();
    render(card());
    ipc.mockResolvedValueOnce([pending()]);
    await act(async () => { fireEvent.click(load()); });
    fireEvent.click(screen.getByText("Check the release"));
    await act(async () => { await vi.advanceTimersByTimeAsync(120_001); });
    expect(screen.getByRole("alert")).toHaveTextContent(t("stale"));
    expect(writes()).toHaveLength(0);
  });

  it.each([
    ["APPROVAL_STALE", "stale"], ["DEVICE_APPROVAL_UNAVAILABLE", "uncertain"], ["HOST_UNAVAILABLE", "uncertain"],
    ["DEVICE_TOKEN_REQUIRED", "forbidden"], ["ORCHESTRATOR_HANDOVER", "unavailable"],
  ] as const)("discards a failed ticket and does not retry the write on refresh (%s)", async (code, key) => {
    const user = await review();
    ipc.mockRejectedValueOnce({ code, message: "never display this raw remote error" });
    await user.click(confirm());
    expect(screen.getByRole("alert")).toHaveTextContent(t(key));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(toast.success).not.toHaveBeenCalled();
    ipc.mockResolvedValueOnce([{ ...pending(), approvalId: "new-ticket" }]);
    await user.click(load());
    expect(await screen.findByText("Check the release")).toBeVisible();
    expect(writes()).toHaveLength(1);
  });

  it("reports an uncertain outcome if the device goes offline during submission", async () => {
    await review();
    let fail!: () => void;
    ipc.mockImplementationOnce(() => new Promise((_, reject) => { fail = () => reject(new Error("offline")); }));
    fireEvent.click(confirm());
    act(() => useDevicesStore.setState({ snapshots: { [device.id]: { ...snapshot, online: false } } }));
    await act(async () => { fail(); });
    expect(toast.warning).toHaveBeenCalledWith(expect.stringContaining(t("uncertain")));
    expect(writes()).toHaveLength(1);
    expect(ipc).toHaveBeenCalledTimes(2);
  });

  it("removes confirmation on disconnect and never reuses a ticket on reconnect", async () => {
    await review();
    act(() => useDevicesStore.setState({ snapshots: { [device.id]: { ...snapshot, online: false } } }));
    expect(screen.queryByRole("dialog")).toBeNull();
    act(() => useDevicesStore.setState({ snapshots: { [device.id]: snapshot } }));
    expect(screen.queryByText("Check the release")).toBeNull();
    expect(writes()).toHaveLength(0);
  });

  it.each([
    ["REMOTE_APPROVAL_DISABLED", "disabled"], ["DEVICE_APPROVAL_UNSUPPORTED", "unsupported"],
    ["DEVICE_APPROVAL_UNAVAILABLE", "offline"],
  ] as const)("does not show an empty list for %s", async (code, key) => {
    const user = userEvent.setup();
    render(card());
    ipc.mockRejectedValueOnce({ code, message: "fixture" });
    await user.click(load());
    expect(screen.getByRole("alert")).toHaveTextContent(t(key));
    expect(screen.queryByText(t("empty"))).toBeNull();
    expect(writes()).toHaveLength(0);
  });
});
