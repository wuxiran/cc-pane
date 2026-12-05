import "@/i18n";
import i18n from "i18next";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { dshService, type DshEnvironmentInfo } from "@/services/dshService";
import { resetDshEnvironmentCache } from "@/hooks/useDshEnvironment";
import DshLinkDialog from "./DshLinkDialog";

vi.mock("@/services/runtime", () => ({ isTauriRuntime: () => true }));

const env = (over: Partial<DshEnvironmentInfo>): DshEnvironmentInfo => ({
  available: true, unavailableReason: null, userHome: "/Users/me/.dsh", link: "none",
  managedHome: "/data/dsh-home", ...over,
});

beforeEach(async () => {
  await i18n.changeLanguage("en");
  resetDshEnvironmentCache();
  vi.restoreAllMocks();
});

describe("DshLinkDialog", () => {
  it("asks once when a user environment is found and nothing was decided", async () => {
    vi.spyOn(dshService, "getEnvironment").mockResolvedValue(env({}));
    const link = vi.spyOn(dshService, "link").mockResolvedValue({
      userHome: "/Users/me/.dsh", changes: ["a", "b"], conflicts: [], skippedLive: [], errors: [],
    });
    render(<DshLinkDialog />);
    expect(await screen.findByTestId("dsh-link-dialog")).toBeTruthy();
    expect(screen.getByText(/\/Users\/me\/\.dsh/)).toBeTruthy();
    await act(async () => { fireEvent.click(screen.getByText("Copy into CC-Panes")); });
    expect(link).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(screen.queryByTestId("dsh-link-dialog")).toBeNull());
  });

  it("remembers a refusal", async () => {
    vi.spyOn(dshService, "getEnvironment").mockResolvedValue(env({}));
    const decline = vi.spyOn(dshService, "decline").mockResolvedValue();
    render(<DshLinkDialog />);
    await screen.findByTestId("dsh-link-dialog");
    await act(async () => { fireEvent.click(screen.getByText("No, don't ask again")); });
    expect(decline).toHaveBeenCalledTimes(1);
  });

  it.each(["linked", "declined"] as const)("stays quiet once the user chose %s", async (link) => {
    const get = vi.spyOn(dshService, "getEnvironment").mockResolvedValue(env({ link }));
    render(<DshLinkDialog />);
    await waitFor(() => expect(get).toHaveBeenCalled());
    await act(async () => {});
    expect(screen.queryByTestId("dsh-link-dialog")).toBeNull();
  });

  it("stays quiet without a user environment", async () => {
    const get = vi.spyOn(dshService, "getEnvironment").mockResolvedValue(env({ userHome: null }));
    render(<DshLinkDialog />);
    await waitFor(() => expect(get).toHaveBeenCalled());
    await act(async () => {});
    expect(screen.queryByTestId("dsh-link-dialog")).toBeNull();
  });
});
