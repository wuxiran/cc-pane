import i18n from "@/i18n";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "@/components/ui/toast";
import { settingsService } from "@/services";
import { getLocalDeviceInfo } from "@/services/deviceService";
import { isTauriRuntime } from "@/services/runtime";
import { useOrchestratorStatus } from "@/hooks/useOrchestratorStatus";
import { useSettingsStore } from "@/stores";
import type { AppSettings, OrchestratorStatus, WebAccessSettings, WebAccessStatus } from "@/types";
import WebAccessSection from "./WebAccessSection";

vi.mock("@/services/runtime", () => ({
  isTauriRuntime: vi.fn(() => true),
  isWebRuntime: vi.fn(() => false),
  invokeIfTauri: vi.fn(async () => undefined),
  listenIfTauri: vi.fn(async () => () => {}),
  listenWebviewIfTauri: vi.fn(async () => () => {}),
  getCurrentWindowIfTauri: vi.fn(() => null),
  logErrorSafe: vi.fn(),
  logInfoSafe: vi.fn(),
}));

vi.mock("@/services/deviceService", () => ({
  getLocalDeviceInfo: vi.fn(async () => ({ hostname: "测试的MacBook Pro", os: "macOS 15.5", version: "9.9.9" })),
  listDeviceAccess: vi.fn(async () => []),
  startDevicePairing: vi.fn(),
  cancelDevicePairing: vi.fn(async () => undefined),
  revokeDeviceAccess: vi.fn(async () => undefined),
}));

// Tailscale 凭证管理区块一挂载就读钥匙串状态（桌面命令），这里给个「什么都没存」的回应
vi.mock("@/services/accessService", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/accessService")>()),
  getTailscaleCredentialStatus: vi.fn(async () => ({ keychainAvailable: true, authKeySaved: false, apiTokenSaved: false })),
}));

vi.mock("@/services/updaterService", () => ({
  checkUpdateSilent: vi.fn(async () => undefined),
  checkForAppUpdates: vi.fn(async () => undefined),
}));

vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(async () => "9.9.9"),
}));

vi.mock("@/hooks/useOrchestratorStatus", () => ({
  useOrchestratorStatus: vi.fn(() => null),
}));

vi.mock("@/services/settingsService", () => ({
  settingsService: {
    getWebAccessStatus: vi.fn(),
    setWebAccessPassword: vi.fn(),
    startWebAccess: vi.fn(),
    stopWebAccess: vi.fn(),
    restartWebAccess: vi.fn(),
    openWebAccess: vi.fn(),
  },
}));

vi.mock("@/components/ui/toast", () => ({
  toast: {
    error: vi.fn(),
    success: vi.fn(),
  },
}));

const idleStatus: WebAccessStatus = {
  enabled: true,
  running: false,
  pid: null,
  url: "http://127.0.0.1:18080",
  bindHost: "127.0.0.1",
  port: 18080,
  lanRequested: false,
  lanActive: false,
  authRequired: false,
  passwordConfigured: false,
};

function createValue(overrides: Partial<WebAccessSettings> = {}): WebAccessSettings {
  return {
    enabled: false,
    autoOpen: false,
    port: 18080,
    allowLan: false,
    ipWhitelist: [],
    authEnabled: false,
    username: "admin",
    passwordSalt: null,
    passwordHash: null,
    lockOnIdleMinutes: 30,
    remoteReadOnly: false,
    remoteAuthenticatedWrite: false,
    ...overrides,
  };
}

const loadSettingsMock = vi.fn(async () => {});

describe("WebAccessSection", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    await i18n.changeLanguage("zh-CN");
    vi.mocked(useOrchestratorStatus).mockReturnValue(null);
    vi.mocked(isTauriRuntime).mockReturnValue(true);
    vi.mocked(settingsService.getWebAccessStatus).mockResolvedValue(idleStatus);
    useSettingsStore.setState({
      settings: { webAccess: createValue() } as AppSettings,
      loadSettings: loadSettingsMock,
    });
  });

  it("fetches and renders the service status on mount", async () => {
    render(<WebAccessSection value={createValue()} onChange={vi.fn()} />);
    await act(async () => {});

    expect(await screen.findByText(/未运行 · http:\/\/127\.0\.0\.1:18080/)).toBeInTheDocument();
  });

  it("leads with the local device card: version, running Web URL and update status", async () => {
    vi.mocked(settingsService.getWebAccessStatus).mockResolvedValue({ ...idleStatus, running: true });
    render(<WebAccessSection value={createValue()} onChange={vi.fn()} />);
    await act(async () => {});

    const device = await screen.findByTestId("device-info-section");
    expect(device).toHaveTextContent("本机");
    expect(device).toHaveTextContent("v9.9.9");
    expect(device).toHaveTextContent("http://127.0.0.1:18080");
    await waitFor(() =>
      expect(screen.getByTestId("device-info-update-status")).toHaveTextContent("已是最新版本"),
    );
  });

  it("titles the local device card with the hostname from the desktop command", async () => {
    render(<WebAccessSection value={createValue()} onChange={vi.fn()} />);
    await act(async () => {});

    const device = await screen.findByTestId("device-info-section");
    await waitFor(() =>
      expect(within(device).getByRole("heading", { name: "测试的MacBook Pro" })).toBeInTheDocument(),
    );
    expect(device).toHaveTextContent("本机");
    expect(screen.getByTestId("device-info-os")).toHaveTextContent("macOS 15.5");
  });

  it("falls back to the 本机 title and UA OS label when the command fails", async () => {
    vi.mocked(getLocalDeviceInfo).mockRejectedValueOnce(new Error("unavailable"));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    render(<WebAccessSection value={createValue()} onChange={vi.fn()} />);
    await act(async () => {});

    const device = await screen.findByTestId("device-info-section");
    await waitFor(() => expect(warn).toHaveBeenCalled());
    expect(within(device).getByRole("heading", { name: "本机" })).toBeInTheDocument();
    expect(screen.getByTestId("device-info-os")).not.toHaveTextContent("macOS 15.5");
    warn.mockRestore();
  });

  it("emits enabled/autoOpen/authEnabled switch changes", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<WebAccessSection value={createValue()} onChange={onChange} />);
    await act(async () => {});

    const switches = screen.getAllByRole("switch");
    // 顺序：enabled → autoOpen → authEnabled → allowLan
    await user.click(switches[0]);
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ enabled: true }));

    await user.click(switches[1]);
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ autoOpen: true }));

    await user.click(switches[2]);
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ authEnabled: true }));
  });

  it("resets the port to 18080 via the reset button", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<WebAccessSection value={createValue({ port: 9999 })} onChange={onChange} />);
    await act(async () => {});

    await user.click(screen.getByRole("button", { name: /重置/ }));

    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ port: 18080 }));
  });

  it("keeps LAN access locked until auth is enabled and a password exists", async () => {
    useSettingsStore.setState({ settings: { webAccess: createValue() } as AppSettings });
    const { rerender } = render(<WebAccessSection value={createValue()} onChange={vi.fn()} />);
    await act(async () => {});

    let switches = screen.getAllByRole("switch");
    expect(switches[3]).toBeDisabled();

    rerender(
      <WebAccessSection
        value={createValue({ authEnabled: true, passwordHash: "hash" })}
        onChange={vi.fn()}
      />,
    );
    switches = screen.getAllByRole("switch");
    expect(switches[3]).not.toBeDisabled();
  });

  it("falls back to the stored password hash to unlock LAN access", async () => {
    useSettingsStore.setState({
      settings: { webAccess: createValue({ passwordHash: "stored-hash" }) } as AppSettings,
    });
    render(
      <WebAccessSection value={createValue({ authEnabled: true })} onChange={vi.fn()} />,
    );
    await act(async () => {});

    expect(screen.getAllByRole("switch")[3]).not.toBeDisabled();
  });

  it("splits the IP whitelist on newlines and commas, dropping blanks", async () => {
    const onChange = vi.fn();
    render(<WebAccessSection value={createValue()} onChange={onChange} />);
    await act(async () => {});

    fireEvent.change(screen.getByPlaceholderText("192.168.1.20"), {
      target: { value: "192.168.1.20\n10.0.0.1, ,192.168.1.30" },
    });

    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({ ipWhitelist: ["192.168.1.20", "10.0.0.1", "192.168.1.30"] }),
    );
  });

  it("saves the password then reloads settings and status", async () => {
    const user = userEvent.setup();
    vi.mocked(settingsService.setWebAccessPassword).mockResolvedValue(undefined as never);
    render(<WebAccessSection value={createValue()} onChange={vi.fn()} />);
    await act(async () => {});

    await user.type(screen.getByPlaceholderText(/请输入 Web 登录密码/), "s3cret");
    await user.click(screen.getByRole("button", { name: /保存密码/ }));

    await waitFor(() =>
      expect(settingsService.setWebAccessPassword).toHaveBeenCalledWith("s3cret"),
    );
    expect(loadSettingsMock).toHaveBeenCalled();
    expect(toast.success).toHaveBeenCalled();
    // 输入框被清空
    expect(screen.getByPlaceholderText(/请输入 Web 登录密码/)).toHaveValue("");
  });

  it("shows an error toast when saving the password fails", async () => {
    const user = userEvent.setup();
    vi.mocked(settingsService.setWebAccessPassword).mockRejectedValue(new Error("io"));
    render(<WebAccessSection value={createValue()} onChange={vi.fn()} />);
    await act(async () => {});

    await user.click(screen.getByRole("button", { name: /保存密码/ }));

    await waitFor(() => expect(toast.error).toHaveBeenCalled());
  });

  it("drives the web service lifecycle buttons in desktop runtime", async () => {
    const user = userEvent.setup();
    const runningStatus = { ...idleStatus, running: true };
    vi.mocked(settingsService.startWebAccess).mockResolvedValue(runningStatus);
    vi.mocked(settingsService.stopWebAccess).mockResolvedValue(idleStatus);
    vi.mocked(settingsService.restartWebAccess).mockResolvedValue(runningStatus);
    vi.mocked(settingsService.openWebAccess).mockResolvedValue(undefined as never);
    render(<WebAccessSection value={createValue()} onChange={vi.fn()} />);
    await act(async () => {});

    await user.click(screen.getByRole("button", { name: /打开 Web/ }));
    await waitFor(() => expect(settingsService.openWebAccess).toHaveBeenCalled());

    await user.click(screen.getByRole("button", { name: /启动/ }));
    expect(await screen.findByText(/^运行中/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /停止/ }));
    expect(await screen.findByText(/^未运行/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /重启/ }));
    expect(await screen.findByText(/^运行中/)).toBeInTheDocument();
    expect(settingsService.restartWebAccess).toHaveBeenCalled();
  });

  it("hides start/stop/restart outside the desktop runtime", async () => {
    vi.mocked(isTauriRuntime).mockReturnValue(false);
    render(<WebAccessSection value={createValue()} onChange={vi.fn()} />);
    await act(async () => {});

    expect(screen.getByRole("button", { name: /打开 Web/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^启动$/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /停止/ })).not.toBeInTheDocument();
  });

  it("edits background settings only on the desktop, independently of Web access", async () => {
    const user = userEvent.setup();
    const props = {
      value: createValue({ enabled: false }),
      onChange: vi.fn(),
      orchestrator: { bindMode: "loopback" as const, allowMcpYoloProfiles: false, followAgentLaunch: false },
      onOrchestratorChange: vi.fn(),
    };
    const view = render(<WebAccessSection {...props} />);
    await user.click(screen.getByRole("switch", { name: "允许远程审批" }));
    expect(props.onOrchestratorChange).toHaveBeenCalledWith({
      ...props.orchestrator,
      background: { remoteApproval: true },
    });
    expect(props.onChange).not.toHaveBeenCalled();
    expect(settingsService.startWebAccess).not.toHaveBeenCalled();
    vi.mocked(isTauriRuntime).mockReturnValue(false);
    view.rerender(<WebAccessSection {...props} />);
    expect(screen.queryByRole("switch", { name: "允许远程审批" })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "后台能力" })).not.toBeInTheDocument();
    expect(screen.queryByRole("combobox", { name: "编排宿主" })).not.toBeInTheDocument();
    await user.click(document.getElementById("web-access-enabled")!);
    expect(props.onChange).toHaveBeenCalledWith({ ...props.value, enabled: true });
  });

  it("keeps the desktop default and preserves unrelated settings when opting in to a host", async () => {
    const user = userEvent.setup();
    const change = vi.fn();
    const config = { bindMode: "loopback" as const, allowMcpYoloProfiles: false, followAgentLaunch: true };
    const props = { value: createValue(), onChange: vi.fn(), onOrchestratorChange: change };
    const view = render(<WebAccessSection {...props} orchestrator={config} />);
    await act(async () => {});
    const host = () => screen.getByRole("combobox", { name: "编排宿主" });
    expect(host()).toHaveTextContent("桌面端");
    expect(change).not.toHaveBeenCalled();
    await user.click(host());
    await user.click(await screen.findByRole("option", { name: "自动（预览）" }));
    expect(change).toHaveBeenCalledWith({ ...config, host: "auto" });

    vi.mocked(useOrchestratorStatus).mockReturnValue({
      host: "daemon", coordinated: true, epoch: 7, port: 57001, bind: null,
      lifecycle: "ready", attempt: null, lastError: null, nextRetryAt: null,
    });
    view.rerender(<WebAccessSection {...props} orchestrator={{ ...config, host: "auto" }} />);
    expect(screen.getByText("本地后台服务 · 端口 57001")).toBeInTheDocument();
    await user.click(host());
    await user.click(await screen.findByRole("option", { name: "桌面端" }));
    expect(change).toHaveBeenLastCalledWith({ ...config, host: "desktop" });
  });

  it("shows orchestrator lifecycle, retry timing, and the last bind error", async () => {
    vi.mocked(useOrchestratorStatus).mockReturnValue({
      port: null,
      bind: { host: "127.0.0.1", mode: "auto", reason: "test" },
      lifecycle: "binding",
      attempt: 2,
      lastError: "port occupied",
      nextRetryAt: Date.now() + 1_000,
    } satisfies OrchestratorStatus);

    render(
      <WebAccessSection
        value={createValue()}
        onChange={vi.fn()}
        orchestrator={{ bindMode: "auto", allowMcpYoloProfiles: false, followAgentLaunch: false }}
        onOrchestratorChange={vi.fn()}
      />,
    );
    await act(async () => {});

    expect(screen.getByText(/运行状态：正在绑定/)).toBeInTheDocument();
    expect(screen.getByText(/第 2 次绑定/)).toBeInTheDocument();
    expect(screen.getByText(/最近错误：port occupied/)).toBeInTheDocument();
  });

  it("renders the MCP YOLO risk copy in both languages and updates the permission", async () => {
    const user = userEvent.setup();
    const onOrchestratorChange = vi.fn();
    const { rerender } = render(
      <WebAccessSection
        value={createValue()}
        onChange={vi.fn()}
        orchestrator={{ bindMode: "auto", allowMcpYoloProfiles: false, followAgentLaunch: false }}
        onOrchestratorChange={onOrchestratorChange}
      />,
    );
    await act(async () => {});

    const yoloSwitch = screen.getByRole("switch", { name: "允许 agent 管理 YOLO 启动配置" });
    expect(screen.getByText(/--dangerously-skip-permissions/)).toBeInTheDocument();
    await user.click(yoloSwitch);
    expect(onOrchestratorChange).toHaveBeenCalledWith({
      bindMode: "auto",
      allowMcpYoloProfiles: true,
      followAgentLaunch: false,
    });

    await act(async () => {
      await i18n.changeLanguage("en");
    });
    rerender(
      <WebAccessSection
        value={createValue()}
        onChange={vi.fn()}
        orchestrator={{ bindMode: "auto", allowMcpYoloProfiles: false, followAgentLaunch: false }}
        onOrchestratorChange={onOrchestratorChange}
      />,
    );
    expect(screen.getByText("Allow agents to manage YOLO launch profiles")).toBeInTheDocument();
    expect(screen.getByText(/--dangerously-skip-permissions/)).toBeInTheDocument();
  });
  it("toggles follow-agent-launch through its switch", async () => {
    const user = userEvent.setup();
    const onOrchestratorChange = vi.fn();
    render(
      <WebAccessSection
        value={createValue()}
        onChange={vi.fn()}
        orchestrator={{ bindMode: "auto", allowMcpYoloProfiles: false, followAgentLaunch: false }}
        onOrchestratorChange={onOrchestratorChange}
      />,
    );
    await act(async () => {});

    await user.click(screen.getByRole("switch", { name: i18n.t("settings:followAgentLaunch") }));
    expect(onOrchestratorChange).toHaveBeenCalledWith({
      bindMode: "auto",
      allowMcpYoloProfiles: false,
      followAgentLaunch: true,
    });
  });

  it("toggles allow-remote-callers through its switch, off by default", async () => {
    const user = userEvent.setup();
    const onOrchestratorChange = vi.fn();
    render(
      <WebAccessSection
        value={createValue()}
        onChange={vi.fn()}
        orchestrator={{ bindMode: "auto", allowMcpYoloProfiles: false, followAgentLaunch: false }}
        onOrchestratorChange={onOrchestratorChange}
      />,
    );
    await act(async () => {});

    const toggle = screen.getByRole("switch", { name: i18n.t("settings:allowRemoteCallers") });
    expect(toggle).not.toBeChecked();
    await user.click(toggle);
    expect(onOrchestratorChange).toHaveBeenCalledWith({
      bindMode: "auto",
      allowMcpYoloProfiles: false,
      followAgentLaunch: false,
      allowRemoteCallers: true,
    });
  });
});
