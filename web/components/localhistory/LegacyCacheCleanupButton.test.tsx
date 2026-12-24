import "@/i18n";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mockTauriInvoke, resetTauriInvoke } from "@/test/utils/mockTauriInvoke";
import LegacyCacheCleanupButton from "./LegacyCacheCleanupButton";

const { confirmMock, okMock, errMock } = vi.hoisted(() => ({
  confirmMock: vi.fn(),
  okMock: vi.fn(),
  errMock: vi.fn(),
}));

vi.mock("@/services/nativeDialog", () => ({ nativeConfirm: confirmMock }));
vi.mock("@/lib/feedback", () => ({ toastOk: okMock, toastErr: errMock }));

function renderButton() {
  render(<LegacyCacheCleanupButton projectPath="/tmp/project" />);
  return screen.getByRole("button");
}

describe("LegacyCacheCleanupButton", () => {
  beforeEach(() => {
    confirmMock.mockReset();
    okMock.mockReset();
    errMock.mockReset();
  });
  afterEach(() => resetTauriInvoke());

  it("does nothing when the user cancels", async () => {
    confirmMock.mockResolvedValue(false);
    mockTauriInvoke({});
    fireEvent.click(renderButton());
    await waitFor(() => expect(confirmMock).toHaveBeenCalled());
    expect(confirmMock.mock.calls[0][0]).toMatch(/升级后创建的标签.*无法恢复|unable to restore labels created after the upgrade/);
    expect(invoke).not.toHaveBeenCalledWith("cleanup_legacy_project_cache", expect.anything());
  });

  it("cleans up and reports the removed files", async () => {
    confirmMock.mockResolvedValue(true);
    mockTauriInvoke({
      cleanup_legacy_project_cache: { removedFiles: 3, freedBytes: 2048, failedFiles: 0 },
    });
    fireEvent.click(renderButton());
    await waitFor(() => expect(okMock).toHaveBeenCalled());
    expect(invoke).toHaveBeenCalledWith("cleanup_legacy_project_cache", {
      projectPath: "/tmp/project",
    });
    expect(String(okMock.mock.calls[0][0])).toContain("3");
  });

  it("surfaces partial failures as an error toast", async () => {
    confirmMock.mockResolvedValue(true);
    mockTauriInvoke({
      cleanup_legacy_project_cache: { removedFiles: 1, freedBytes: 10, failedFiles: 2 },
    });
    fireEvent.click(renderButton());
    await waitFor(() => expect(errMock).toHaveBeenCalled());
    expect(String(errMock.mock.calls[0][0])).toContain("2");
  });
});
