import "@/i18n";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Transfer } from "@/types/transfer";

vi.mock("@/components/ui/toast", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock("@/services/filePreviewService", () => ({
  canUseLocalFileActions: vi.fn(() => true),
  filePreviewService: { runDesktopAction: vi.fn(async () => undefined) },
}));
vi.mock("@/services/transferService", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/services/transferService")>();
  return {
    ...actual,
    listTransfers: vi.fn(),
    deleteTransfer: vi.fn(async () => undefined),
    onTransfersChanged: vi.fn(async () => () => {}),
  };
});

import * as transferService from "@/services/transferService";
import { filePreviewService } from "@/services/filePreviewService";
import TransferHistoryList from "./TransferHistoryList";

const base = {
  mimeType: "application/pdf",
  sender: "desktop" as const,
  createdAt: Date.UTC(2026, 11, 7, 8, 0),
  expiresAt: Date.UTC(2026, 11, 14, 8, 0),
};

const toPhone: Transfer = {
  ...base,
  id: "t-phone",
  direction: "toPhone",
  fileName: "report.pdf",
  size: 2048,
  path: "/Users/x/report.pdf",
  targetDeviceId: null,
  deliveredTo: ["dev-1"],
  delivered: true,
  note: "周报",
};

const pending: Transfer = {
  ...base,
  id: "t-pending",
  direction: "toPhone",
  fileName: "build.ipa",
  size: 10,
  path: "/Users/x/build.ipa",
  targetDeviceId: "dev-2",
  deliveredTo: [],
  delivered: false,
};

const upload: Transfer = {
  ...base,
  id: "t-up",
  direction: "toComputer",
  fileName: "IMG_1.HEIC",
  size: 5 * 1024 * 1024,
  path: "/Users/x/.cc-panes/uploads/20261207_IMG_1.HEIC",
  sender: "device",
  senderLabel: "wu 的 iPhone",
  sourceDeviceId: "dev-1",
  delivered: false,
};

const devices = [
  { id: "dev-1", name: "wu 的 iPhone", hint: "", createdAt: "" },
  { id: "dev-2", name: "Pixel", hint: "", createdAt: "" },
];

describe("TransferHistoryList", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(transferService.listTransfers).mockResolvedValue([toPhone, pending, upload]);
  });

  it("shows both directions with device names and delivery status", async () => {
    render(<TransferHistoryList devices={devices} />);
    const delivered = await screen.findByTestId("transfer-row-t-phone");
    expect(delivered).toHaveTextContent("report.pdf");
    expect(delivered).toHaveTextContent(/所有已配对设备|all paired devices/);
    expect(delivered).toHaveTextContent(/已送达 wu 的 iPhone|Delivered to wu 的 iPhone/);
    expect(delivered).toHaveTextContent("2.0 KB");
    expect(delivered).toHaveTextContent("周报");

    const waiting = screen.getByTestId("transfer-row-t-pending");
    expect(waiting).toHaveTextContent(/发往 Pixel|To Pixel/);
    expect(waiting).toHaveTextContent(/等待手机接收|Waiting for the phone/);

    const received = screen.getByTestId("transfer-row-t-up");
    expect(received).toHaveTextContent(/来自 wu 的 iPhone|From wu 的 iPhone/);
    expect(received).toHaveTextContent("5.0 MB");
  });

  it("reveals uploads and deletes records", async () => {
    const user = userEvent.setup();
    render(<TransferHistoryList devices={devices} />);
    await screen.findByTestId("transfer-row-t-up");

    await user.click(screen.getByRole("button", { name: /在文件管理器中显示|Show in file manager/ }));
    expect(filePreviewService.runDesktopAction).toHaveBeenCalledWith(upload.path, "reveal");

    await user.click(screen.getByRole("button", { name: /撤回|Recall/ }));
    expect(transferService.deleteTransfer).toHaveBeenCalledWith("t-pending");
    await waitFor(() => expect(transferService.listTransfers).toHaveBeenCalledTimes(2));
  });

  it("shows an empty hint and load errors", async () => {
    vi.mocked(transferService.listTransfers).mockResolvedValueOnce([]);
    const { unmount } = render(<TransferHistoryList devices={[]} />);
    expect(await screen.findByText(/还没有传输记录|No transfers yet/)).toBeInTheDocument();
    unmount();
    vi.mocked(transferService.listTransfers).mockRejectedValueOnce(new Error("boom"));
    render(<TransferHistoryList devices={[]} />);
    expect(await screen.findByText(/boom/)).toBeInTheDocument();
  });
});
