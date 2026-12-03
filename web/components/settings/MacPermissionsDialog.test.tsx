import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import MacPermissionsDialog from "./MacPermissionsDialog";
import MacPermissionsPanel from "./MacPermissionsPanel";
import {
  getMacPrivacyStatus,
  openAccessibilitySettings,
  openFullDiskAccessSettings,
  requestAccessibilityAccess,
} from "@/services/macPrivacyService";

vi.mock("@/services/macPrivacyService", () => ({
  getMacPrivacyStatus: vi.fn(),
  openFullDiskAccessSettings: vi.fn(() => Promise.resolve()),
  openAccessibilitySettings: vi.fn(() => Promise.resolve()),
  requestAccessibilityAccess: vi.fn(() => Promise.resolve(false)),
}));

const missingBoth = { fullDiskAccess: "denied", daemonAttributionDrifted: false, accessibility: false } as const;
const allGood = { fullDiskAccess: "granted", daemonAttributionDrifted: false, accessibility: true } as const;

describe("MacPermissionsDialog", () => {
  beforeEach(() => window.localStorage.clear());
  afterEach(() => vi.clearAllMocks());

  it("pops up on launch when a permission is missing, and 'don't show again' sticks", async () => {
    vi.mocked(getMacPrivacyStatus).mockResolvedValue(missingBoth);
    const { unmount } = render(<MacPermissionsDialog />);
    expect(await screen.findByTestId("mac-permissions-dialog")).toBeInTheDocument();
    expect(screen.getByTestId("mac-permission-full-disk")).toBeInTheDocument();
    expect(screen.getByTestId("mac-permission-accessibility")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("mac-permissions-dismiss"));
    await waitFor(() => expect(screen.queryByTestId("mac-permissions-dialog")).toBeNull());
    unmount();

    render(<MacPermissionsDialog />);
    await waitFor(() => expect(getMacPrivacyStatus).toHaveBeenCalledTimes(2));
    expect(screen.queryByTestId("mac-permissions-dialog")).toBeNull();
  });

  it("stays closed when everything is granted or off macOS", async () => {
    vi.mocked(getMacPrivacyStatus).mockResolvedValue(allGood);
    const { unmount } = render(<MacPermissionsDialog />);
    await waitFor(() => expect(getMacPrivacyStatus).toHaveBeenCalled());
    expect(screen.queryByTestId("mac-permissions-dialog")).toBeNull();
    unmount();
    vi.mocked(getMacPrivacyStatus).mockResolvedValue(null);
    render(<MacPermissionsDialog />);
    await waitFor(() => expect(getMacPrivacyStatus).toHaveBeenCalledTimes(2));
    expect(screen.queryByTestId("mac-permissions-dialog")).toBeNull();
  });
});

describe("MacPermissionsPanel", () => {
  afterEach(() => vi.clearAllMocks());

  it("asks the system for Accessibility, then opens its pane; Full Disk opens its own pane", async () => {
    const onChanged = vi.fn();
    render(<MacPermissionsPanel status={missingBoth} onChanged={onChanged} />);
    fireEvent.click(screen.getByTestId("mac-permission-accessibility-action"));
    await waitFor(() => expect(openAccessibilitySettings).toHaveBeenCalledTimes(1));
    expect(requestAccessibilityAccess).toHaveBeenCalledTimes(1);
    expect(onChanged).toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("mac-permission-full-disk-action"));
    expect(openFullDiskAccessSettings).toHaveBeenCalledTimes(1);
  });

  it("hides the action once a permission is on", () => {
    render(<MacPermissionsPanel status={allGood} />);
    expect(screen.queryByTestId("mac-permission-full-disk-action")).toBeNull();
    expect(screen.queryByTestId("mac-permission-accessibility-action")).toBeNull();
  });
});
