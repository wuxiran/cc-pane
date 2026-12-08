import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import AgentBrowserSetting, { EGO_LITE_URL } from "./AgentBrowserSetting";
import { egoBrowserStatus } from "@/services/environmentService";
import { terminalPathLinkService } from "@/services/terminalPathLinkService";

vi.mock("@/services/environmentService", () => ({ egoBrowserStatus: vi.fn() }));
vi.mock("@/services/terminalPathLinkService", () => ({
  terminalPathLinkService: { openExternalUrl: vi.fn(() => Promise.resolve()) },
}));

describe("AgentBrowserSetting", () => {
  beforeEach(() => vi.clearAllMocks());

  it("shows the detected ego-browser version and no download button", async () => {
    vi.mocked(egoBrowserStatus).mockResolvedValue({ installed: true, version: "2.2.1" });
    render(<AgentBrowserSetting value="ego" onChange={vi.fn()} selectTriggerClass="" />);
    expect(await screen.findByTestId("ego-browser-status")).toHaveTextContent("2.2.1");
    expect(screen.queryByRole("button", { name: /下载 ego lite|Download ego lite/ })).toBeNull();
  });

  it("offers the ego lite download when the command is missing", async () => {
    vi.mocked(egoBrowserStatus).mockResolvedValue({ installed: false, version: null });
    const user = userEvent.setup();
    render(<AgentBrowserSetting value="ego" onChange={vi.fn()} selectTriggerClass="" />);
    await user.click(await screen.findByRole("button", { name: /下载 ego lite|Download ego lite/ }));
    expect(terminalPathLinkService.openExternalUrl).toHaveBeenCalledWith(EGO_LITE_URL);
  });

  it("tolerates an old backend returning nothing", async () => {
    vi.mocked(egoBrowserStatus).mockResolvedValue(undefined as never);
    render(<AgentBrowserSetting value={undefined} onChange={vi.fn()} selectTriggerClass="" />);
    await waitFor(() => expect(egoBrowserStatus).toHaveBeenCalled());
    expect(screen.queryByTestId("ego-browser-status")).toBeNull();
    expect(screen.getByRole("combobox")).toHaveTextContent(/内置|built-in/);
  });

  it("switches to ego lite", async () => {
    vi.mocked(egoBrowserStatus).mockResolvedValue({ installed: true, version: null });
    const onChange = vi.fn();
    const user = userEvent.setup();
    render(<AgentBrowserSetting value="builtin" onChange={onChange} selectTriggerClass="" />);
    await user.click(screen.getByRole("combobox"));
    await user.click(await screen.findByRole("option", { name: "ego lite" }));
    expect(onChange).toHaveBeenCalledWith("ego");
  });
});
