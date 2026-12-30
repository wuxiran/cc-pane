import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import "@/i18n/tabContextMenuResources";
import { ContextMenu, ContextMenuContent, ContextMenuTrigger } from "@/components/ui/context-menu";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import type { Tab } from "@/types";
import type { LaunchProfile } from "@/types/launch-profile";
import SwitchLaunchProfileMenu from "./SwitchLaunchProfileMenu";

const switchMock = vi.hoisted(() => vi.fn().mockResolvedValue(undefined));
vi.mock("@/hooks/relaunchClaudeTerminals", () => ({ switchClaudeLaunchProfile: switchMock }));

const profile = (id: string, targetTools: string[]) =>
  ({ id, name: id, targetTools, isDefault: false }) as unknown as LaunchProfile;

function open(launchProfileId?: string) {
  render(
    <ContextMenu>
      <ContextMenuTrigger>tab</ContextMenuTrigger>
      <ContextMenuContent>
        <SwitchLaunchProfileMenu tab={{ id: "t-1", launchProfileId } as Tab} />
      </ContextMenuContent>
    </ContextMenu>,
  );
  fireEvent.contextMenu(screen.getByText("tab"));
}

describe("SwitchLaunchProfileMenu", () => {
  beforeEach(() => {
    switchMock.mockClear();
    useLaunchProfilesStore.setState({
      loaded: true,
      profiles: [profile("work", ["claude"]), profile("home", ["claude"]), profile("other-cli", ["codex"])],
    });
  });

  it("只列 Claude 的配置，当前那份不可选，点另一份就切换", async () => {
    open("work");
    fireEvent.click(screen.getByRole("menuitem"));
    const target = await screen.findByRole("menuitem", { name: "home" });
    expect(screen.getByRole("menuitem", { name: "work" })).toHaveAttribute("aria-disabled", "true");
    expect(screen.queryByText("other-cli")).toBeNull();
    fireEvent.click(target);
    await waitFor(() => expect(switchMock).toHaveBeenCalledWith("t-1", { id: "home", name: "home" }));
  });

  it("没有别的配置可换时不显示", () => {
    useLaunchProfilesStore.setState({ profiles: [profile("work", ["claude"])] });
    open("work");
    expect(screen.queryByRole("menuitem")).toBeNull();
  });
});
