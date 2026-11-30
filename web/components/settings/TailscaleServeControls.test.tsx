import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import TailscaleServeControls from "./TailscaleServeControls";
import { getTailscaleServeStatus, startTailscaleServe } from "@/services/accessService";
import { toastErr } from "@/lib/feedback";

vi.mock("@/services/accessService", () => ({
  getTailscaleServeStatus: vi.fn(),
  startTailscaleServe: vi.fn(),
  stopTailscaleServe: vi.fn(),
}));

vi.mock("@/lib/feedback", () => ({
  toastErr: vi.fn(),
  toastOk: vi.fn(),
}));

const OFF = { status: { active: false, url: null }, error: null };

describe("TailscaleServeControls", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(getTailscaleServeStatus).mockResolvedValue(OFF);
  });

  it("没设访问密码时「一键开启」置灰并在按钮下说明原因", async () => {
    render(<TailscaleServeControls onCopy={vi.fn()} passwordReady={false} />);
    const button = await screen.findByTestId("tailscale-serve-start");
    expect(button).toBeDisabled();
    expect(screen.getByTestId("tailscale-serve-error")).toBeInTheDocument();
    fireEvent.click(button);
    expect(startTailscaleServe).not.toHaveBeenCalled();
  });

  it("已发布时即使没有密码也能点关闭", async () => {
    vi.mocked(getTailscaleServeStatus).mockResolvedValue({
      status: { active: true, url: "https://mac.example.ts.net" },
      error: null,
    });
    render(<TailscaleServeControls onCopy={vi.fn()} passwordReady={false} />);
    expect(await screen.findByTestId("tailscale-serve-stop")).toBeEnabled();
    expect(screen.queryByTestId("tailscale-serve-error")).not.toBeInTheDocument();
  });

  it("后端回「没设密码」只显示按钮下的说明，不弹窗", async () => {
    vi.mocked(startTailscaleServe).mockResolvedValue({ status: null, error: { kind: "passwordRequired" } });
    render(<TailscaleServeControls onCopy={vi.fn()} />);
    fireEvent.click(await screen.findByTestId("tailscale-serve-start"));
    expect(await screen.findByTestId("tailscale-serve-error")).toBeInTheDocument();
    expect(toastErr).not.toHaveBeenCalled();
  });

  it("其他失败重复点击用同一个提示 id，不叠多层", async () => {
    vi.mocked(startTailscaleServe).mockResolvedValue({ status: null, error: { kind: "notInstalled" } });
    render(<TailscaleServeControls onCopy={vi.fn()} />);
    const button = await screen.findByTestId("tailscale-serve-start");
    fireEvent.click(button);
    await waitFor(() => expect(toastErr).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(button).toBeEnabled());
    fireEvent.click(button);
    await waitFor(() => expect(toastErr).toHaveBeenCalledTimes(2));
    const ids = vi.mocked(toastErr).mock.calls.map((call) => call[1]?.id);
    expect(ids[0]).toBeTruthy();
    expect(ids[0]).toBe(ids[1]);
  });
});
