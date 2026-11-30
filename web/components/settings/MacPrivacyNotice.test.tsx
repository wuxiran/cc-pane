import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import MacPrivacyNotice from "./MacPrivacyNotice";
import { getMacPrivacyStatus, openFullDiskAccessSettings } from "@/services/macPrivacyService";

vi.mock("@/services/macPrivacyService", () => ({
  getMacPrivacyStatus: vi.fn(),
  openFullDiskAccessSettings: vi.fn(() => Promise.resolve()),
}));

const denied = { fullDiskAccess: "denied", daemonAttributionDrifted: false } as const;

describe("MacPrivacyNotice", () => {
  beforeEach(() => window.localStorage.clear());
  afterEach(() => vi.clearAllMocks());

  it("renders nothing off macOS (status null)", async () => {
    vi.mocked(getMacPrivacyStatus).mockResolvedValue(null);
    const { container } = render(<MacPrivacyNotice variant="home" />);
    await Promise.resolve();
    expect(container).toBeEmptyDOMElement();
  });

  it("home card opens System Settings and can be dismissed for good", async () => {
    vi.mocked(getMacPrivacyStatus).mockResolvedValue(denied);
    const { unmount } = render(<MacPrivacyNotice variant="home" />);
    fireEvent.click(await screen.findByTestId("mac-privacy-open-settings"));
    expect(openFullDiskAccessSettings).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId("mac-privacy-dismiss"));
    expect(screen.queryByTestId("mac-privacy-notice-home")).toBeNull();
    unmount();

    render(<MacPrivacyNotice variant="home" />);
    await Promise.resolve();
    expect(screen.queryByTestId("mac-privacy-notice-home")).toBeNull();
  });

  it("settings card stays visible after the home hint is dismissed", async () => {
    window.localStorage.setItem("cc-panes.macPrivacyHint.dismissed.v1", "1");
    vi.mocked(getMacPrivacyStatus).mockResolvedValue({ ...denied, daemonAttributionDrifted: true });
    render(<MacPrivacyNotice variant="settings" />);
    expect(await screen.findByTestId("mac-privacy-notice-settings")).toBeInTheDocument();
    expect(screen.queryByTestId("mac-privacy-dismiss")).toBeNull();
  });
});
