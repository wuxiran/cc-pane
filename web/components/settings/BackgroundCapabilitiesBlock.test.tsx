import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type { OrchestratorSettings } from "@/types";
import BackgroundCapabilitiesBlock from "./BackgroundCapabilitiesBlock";

const legacy: OrchestratorSettings = {
  host: "desktop",
  bindMode: "loopback",
  allowMcpYoloProfiles: false,
  followAgentLaunch: true,
};

describe("background capability preferences", () => {
  beforeEach(async () => {
    await i18n.changeLanguage("zh-CN");
  });

  it("defaults every missing switch to off without emitting a change", () => {
    const change = vi.fn();
    render(<BackgroundCapabilitiesBlock orchestrator={legacy} onChange={change} />);
    expect(screen.getAllByRole("switch")).toHaveLength(11);
    for (const toggle of screen.getAllByRole("switch")) expect(toggle).not.toBeChecked();
    expect(screen.getByText(/环境变量优先/)).toBeInTheDocument();
    expect(screen.getByText(/环境变量不能覆盖/)).toBeInTheDocument();
    expect(screen.getByText(/不会自动下载、登录或授权/)).toBeInTheDocument();
    expect(change).not.toHaveBeenCalled();
  });

  it.each([
    ["Agent Chat（ACP）", "acp"],
    ["使用本机已安装的 Claude 和 DeepSeek", "preparedEngines"],
    ["Bot 与其他设备的请求", "bots"],
    ["关闭桌面后保持 Web 服务", "web"],
    ["局域网设备发现", "meshDiscovery"],
    ["即时消息（IM）", "im"],
    ["自动化调度", "automations"],
    ["共享 MCP 服务", "sharedMcp"],
    ["重任务并发管理", "heavyJobs"],
    ["登录系统时启动后台服务", "loginStartup"],
    ["允许远程审批", "remoteApproval"],
  ])("enables only %s without changing host mode", async (label, key) => {
    const change = vi.fn();
    const user = userEvent.setup();
    render(<BackgroundCapabilitiesBlock orchestrator={legacy} onChange={change} />);
    await user.click(screen.getByRole("switch", { name: label }));
    expect(change).toHaveBeenCalledTimes(1);
    expect(change).toHaveBeenCalledWith({ ...legacy, background: { [key]: true } });
    expect(legacy.background).toBeUndefined();
  });

  it("preserves other opt-ins and makes revocation explicit", async () => {
    const change = vi.fn();
    const user = userEvent.setup();
    const background = Object.freeze({ remoteApproval: true, bots: true });
    render(<BackgroundCapabilitiesBlock orchestrator={{ ...legacy, background }} onChange={change} />);
    const approval = screen.getByRole("switch", { name: "允许远程审批" });
    expect(approval).toBeChecked();
    expect(screen.getByRole("switch", { name: "登录系统时启动后台服务" })).not.toBeChecked();
    await user.click(approval);
    expect(change).toHaveBeenCalledWith({ ...legacy, background: { remoteApproval: false, bots: true } });
  });
});
