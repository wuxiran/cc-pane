import "@/i18n";
import "@/stores"; // 先完整初始化 stores barrel，避开 services ↔ stores 的循环导入
import "@/i18n/newTabPageResources";
import i18n from "i18next";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LaunchProfile } from "@/types";
import { listCliTools } from "@/services/cliToolService";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import { useStartProfileChoiceStore } from "@/stores/useStartProfileChoiceStore";
import { historyService, type LaunchRecord } from "@/services";
import { agentChatService } from "@/services/agentChatService";
import NewTabStartSection, { defaultProfileYolo, startProfiles } from "./NewTabStartSection";
import { resetLaunchUsageCacheForTests } from "./newTabStartOrder";

vi.mock("@/services/cliToolService", () => ({ listCliTools: vi.fn() }));

const profile = (id: string, targetTools: string[], yoloMode: boolean, isDefault: boolean) =>
  ({ id, name: id, targetTools, yoloMode, isDefault }) as unknown as LaunchProfile;

beforeEach(async () => {
  await i18n.changeLanguage("en");
  resetLaunchUsageCacheForTests();
  useLaunchProfilesStore.setState({ profiles: [], loaded: false });
  useStartProfileChoiceStore.setState({ choices: {} });
  vi.restoreAllMocks();
  vi.spyOn(historyService, "list").mockResolvedValue([]);
  vi.spyOn(agentChatService, "listHistory").mockResolvedValue([]);
  vi.mocked(listCliTools).mockResolvedValue([
    { id: "claude", installed: true }, { id: "codex", installed: true },
  ] as Awaited<ReturnType<typeof listCliTools>>);
});

describe("defaultProfileYolo", () => {
  it("follows the first default profile that targets the CLI", () => {
    const profiles = [
      profile("claude-yolo", ["claude"], true, false),
      profile("claude-default", ["claude"], false, true),
      profile("codex-default", ["codex"], true, true),
    ];
    expect(defaultProfileYolo(profiles, "claude")).toBe(false);
    expect(defaultProfileYolo(profiles, "codex")).toBe(true);
    expect(defaultProfileYolo(profiles, "gemini")).toBe(false);
    expect(defaultProfileYolo([profile("any", [], true, true)], "gemini")).toBe(true);
  });
});

describe("NewTabStartSection", () => {
  it("shows a YOLO badge only on CLIs whose default profile runs YOLO", async () => {
    useLaunchProfilesStore.setState({
      profiles: [profile("codex-default", ["codex"], true, true), profile("claude-default", ["claude"], false, true)],
      loaded: true,
    });
    render(<NewTabStartSection onLaunchCli={vi.fn()} onTerminal={vi.fn()} onAgentChat={vi.fn()} onMore={vi.fn()} />);
    const codex = await screen.findByRole("button", { name: /Codex/ });
    expect(within(codex).getByTestId("new-tab-yolo-badge")).toHaveTextContent("YOLO");
    const claude = screen.getByRole("button", { name: "Claude Code" });
    expect(within(claude).queryByTestId("new-tab-yolo-badge")).toBeNull();
  });

  it("shows the current launch profile and lets the user change it", async () => {
    const user = userEvent.setup();
    const onLaunchCli = vi.fn();
    useLaunchProfilesStore.setState({
      profiles: [
        profile("claude-default", ["claude"], true, true),
        profile("claude-alt", ["claude"], false, false),
        profile("codex-default", ["codex"], true, true),
      ],
      loaded: true,
    });
    render(<NewTabStartSection onLaunchCli={onLaunchCli} onTerminal={vi.fn()} onAgentChat={vi.fn()} onMore={vi.fn()} />);
    await user.click(await screen.findByRole("button", { name: "Claude Code · claude-default" }));
    expect(onLaunchCli).toHaveBeenLastCalledWith("claude", undefined);
    // 只有一份配置的 CLI 不标注，也没有「⋯」
    expect(screen.getByRole("button", { name: "Codex CLI" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Change the launch profile for Codex CLI" })).toBeNull();

    const change = async (index: number) => {
      await user.click(screen.getByRole("button", { name: "Change the launch profile for Claude Code" }));
      const items = await screen.findAllByRole("menuitemradio");
      expect(items.map((item) => item.textContent)).toEqual(["claude-defaultYOLODefault", "claude-alt"]);
      await user.click(items[index]);
    };
    // 选中只改胶囊，不启动
    await change(1);
    expect(onLaunchCli).toHaveBeenCalledTimes(1);
    const claude = await screen.findByRole("button", { name: "Claude Code · claude-alt" });
    expect(within(claude).queryByTestId("new-tab-yolo-badge")).toBeNull();
    await user.click(claude);
    expect(onLaunchCli).toHaveBeenLastCalledWith("claude", "claude-alt");
    expect(localStorage.getItem("cc-panes-start-profile-choices")).toContain("claude-alt");

    // 选回默认 = 清掉选择，继续跟随默认配置
    await change(0);
    await user.click(await screen.findByRole("button", { name: "Claude Code · claude-default" }));
    expect(onLaunchCli).toHaveBeenLastCalledWith("claude", undefined);
    expect(useStartProfileChoiceStore.getState().choices).toEqual({});
  });

  it("treats a bound profile as current only when it fits the CLI", () => {
    const profiles = [
      profile("claude-default", ["claude"], false, true),
      profile("claude-bound", ["claude"], true, false),
      profile("codex-default", ["codex"], false, true),
    ];
    const claude = startProfiles(profiles, "claude", "claude-bound");
    expect(claude.current?.id).toBe("claude-bound");
    // 手动选的优先于绑定；选的那份已删除则退回绑定
    expect(startProfiles(profiles, "claude", "claude-bound", "claude-default").current?.id).toBe("claude-default");
    expect(startProfiles(profiles, "claude", "claude-bound", "gone").current?.id).toBe("claude-bound");
    expect(startProfiles(profiles, "codex", "claude-bound").current?.id).toBe("codex-default");
  });

  it("orders the start buttons by launch frequency and keeps More last", async () => {
    const now = new Date().toISOString();
    vi.mocked(historyService.list).mockResolvedValue([
      { cliTool: "codex", launchedAt: now, projectPath: "/p" },
      { cliTool: "codex", launchedAt: now, projectPath: "/p" },
      { cliTool: "none", launchedAt: now, projectPath: "/p" },
    ] as LaunchRecord[]);
    render(<NewTabStartSection projectPath="/p" onLaunchCli={vi.fn()} onTerminal={vi.fn()} onAgentChat={vi.fn()} onMore={vi.fn()} />);
    await screen.findByRole("button", { name: /Codex/ });
    await vi.waitFor(() => {
      const labels = screen.getAllByRole("button").map((button) => button.getAttribute("aria-label"));
      expect(labels).toEqual(["Codex CLI", "Terminal", "Claude Code", "Agent Chat", "More launch options"]);
    });
  });
});
