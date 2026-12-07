import "@/i18n";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/components/ui/toast", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock("@/services/deviceService", () => ({ listDeviceAccess: vi.fn() }));
vi.mock("@/services/transferService", () => ({ sendToPhone: vi.fn(async () => ({})) }));

import { toast } from "@/components/ui/toast";
import * as deviceService from "@/services/deviceService";
import * as transferService from "@/services/transferService";
import { useSendToPhone } from "./SendToPhone";

function Harness() {
  const { start, dialog } = useSendToPhone();
  return (
    <>
      <button type="button" onClick={() => void start("/p/report.pdf", "report.pdf")}>go</button>
      {dialog}
    </>
  );
}

const device = (id: string, name: string, expired = false) => ({ id, name, hint: "", createdAt: "", expired });

describe("useSendToPhone", () => {
  beforeEach(() => vi.clearAllMocks());

  it("hints how to pair when no device is paired (expired ones don't count)", async () => {
    vi.mocked(deviceService.listDeviceAccess).mockResolvedValue([device("old", "old", true)]);
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByText("go"));
    await waitFor(() => expect(toast.info).toHaveBeenCalled());
    expect(transferService.sendToPhone).not.toHaveBeenCalled();
  });

  it("sends straight away with a single paired device", async () => {
    vi.mocked(deviceService.listDeviceAccess).mockResolvedValue([device("d1", "iPhone")]);
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByText("go"));
    await waitFor(() =>
      expect(transferService.sendToPhone).toHaveBeenCalledWith("/p/report.pdf", { deviceId: null }),
    );
    expect(toast.success).toHaveBeenCalled();
    expect(screen.queryByTestId("send-to-phone-dialog")).toBeNull();
  });

  it("asks which device when several are paired", async () => {
    vi.mocked(deviceService.listDeviceAccess).mockResolvedValue([device("d1", "iPhone"), device("d2", "Pixel")]);
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByText("go"));
    expect(await screen.findByTestId("send-to-phone-dialog")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Pixel" }));
    await waitFor(() =>
      expect(transferService.sendToPhone).toHaveBeenCalledWith("/p/report.pdf", { deviceId: "d2" }),
    );
    await waitFor(() => expect(screen.queryByTestId("send-to-phone-dialog")).toBeNull());
  });

  it("reports send failures", async () => {
    vi.mocked(deviceService.listDeviceAccess).mockResolvedValue([device("d1", "iPhone")]);
    vi.mocked(transferService.sendToPhone).mockRejectedValueOnce(new Error("File not found: /p/report.pdf"));
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByText("go"));
    await waitFor(() => expect(toast.error).toHaveBeenCalled());
    expect(String(vi.mocked(toast.error).mock.calls[0][0])).toContain("File not found");
  });
});
