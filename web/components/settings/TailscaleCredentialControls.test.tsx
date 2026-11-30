import "@/i18n";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import TailscaleCredentialControls from "./TailscaleCredentialControls";
import {
  authorizeTailnetDevice,
  clearTailscaleCredential,
  enableTailnetHttps,
  getTailnetOverview,
  getTailscaleCredentialStatus,
  loginTailscale,
  saveTailscaleCredential,
  type TailscaleCredentialStatus,
} from "@/services/accessService";
import { toastErr } from "@/lib/feedback";
import type { TailscaleCredentialMode, TailscaleStatus } from "@/types";

vi.mock("@/services/accessService", () => ({
  getTailscaleCredentialStatus: vi.fn(),
  saveTailscaleCredential: vi.fn(),
  clearTailscaleCredential: vi.fn(),
  loginTailscale: vi.fn(),
  getTailnetOverview: vi.fn(),
  enableTailnetHttps: vi.fn(),
  authorizeTailnetDevice: vi.fn(),
}));
vi.mock("@/services/terminalPathLinkService", () => ({
  terminalPathLinkService: { openExternalUrl: vi.fn(() => Promise.resolve()) },
}));
vi.mock("@/lib/feedback", () => ({ toastErr: vi.fn(), toastOk: vi.fn() }));

const EMPTY: TailscaleCredentialStatus = { keychainAvailable: true, authKeySaved: false, apiTokenSaved: false };
const SIGNED_OUT: TailscaleStatus = { installed: true, backendState: "NeedsLogin", dnsName: null, tailscaleIps: [] };
const RUNNING: TailscaleStatus = { ...SIGNED_OUT, backendState: "Running" };

function renderControls(
  mode: TailscaleCredentialMode,
  options: { savedMode?: TailscaleCredentialMode; tailscale?: TailscaleStatus | null; onConnected?: () => void; onModeChange?: (mode: TailscaleCredentialMode) => void } = {},
) {
  return render(
    <TailscaleCredentialControls
      mode={mode}
      savedMode={options.savedMode ?? mode}
      onModeChange={options.onModeChange ?? vi.fn()}
      tailscale={options.tailscale === undefined ? SIGNED_OUT : options.tailscale}
      onConnected={options.onConnected ?? vi.fn()}
    />,
  );
}

describe("TailscaleCredentialControls", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(getTailscaleCredentialStatus).mockResolvedValue(EMPTY);
  });

  it("默认「不管理」：没有密钥输入框，也没有登录按钮", async () => {
    renderControls("none");
    await waitFor(() => expect(getTailscaleCredentialStatus).toHaveBeenCalled());
    expect(screen.queryByTestId("tailscale-credential-input")).not.toBeInTheDocument();
    expect(screen.queryByTestId("tailscale-login")).not.toBeInTheDocument();
  });

  it("选了层级但还没保存设置：只提示先保存，不给操作", async () => {
    const onModeChange = vi.fn();
    renderControls("none", { onModeChange });
    fireEvent.click(screen.getByRole("tab", { name: "Auth key" }));
    expect(onModeChange).toHaveBeenCalledWith("authKey");

    renderControls("authKey", { savedMode: "none" });
    await waitFor(() => expect(getTailscaleCredentialStatus).toHaveBeenCalled());
    expect(screen.queryByTestId("tailscale-credential-input")).not.toBeInTheDocument();
    expect(screen.queryByTestId("tailscale-login")).not.toBeInTheDocument();
  });

  it("只引导登录：点击后给出浏览器授权链接，不保存任何东西", async () => {
    vi.mocked(loginTailscale).mockResolvedValue({
      value: { connected: false, authUrl: "https://login.tailscale.com/a/abc" },
      error: null,
    });
    renderControls("guided");
    fireEvent.click(await screen.findByTestId("tailscale-login"));
    expect(await screen.findByTestId("tailscale-auth-url")).toHaveTextContent("https://login.tailscale.com/a/abc");
    expect(saveTailscaleCredential).not.toHaveBeenCalled();
  });

  it("Tailscale 已连接时不显示登录按钮", async () => {
    renderControls("guided", { tailscale: RUNNING });
    await waitFor(() => expect(getTailscaleCredentialStatus).toHaveBeenCalled());
    expect(screen.queryByTestId("tailscale-login")).not.toBeInTheDocument();
  });

  it("Auth key：保存后清空输入框，之后才出现连接按钮；连上后通知上层重新检测", async () => {
    vi.mocked(saveTailscaleCredential).mockResolvedValue({ value: { ...EMPTY, authKeySaved: true }, error: null });
    vi.mocked(loginTailscale).mockResolvedValue({ value: { connected: true, authUrl: null }, error: null });
    const onConnected = vi.fn();
    renderControls("authKey", { onConnected });
    const input = (await screen.findByTestId("tailscale-credential-input")) as HTMLInputElement;
    expect(input.type).toBe("password");
    expect(screen.queryByTestId("tailscale-login")).not.toBeInTheDocument();
    expect(screen.getByTestId("tailscale-credential-save")).toBeDisabled();

    fireEvent.change(input, { target: { value: "tskey-auth-kABC-secret" } });
    fireEvent.click(screen.getByTestId("tailscale-credential-save"));
    await waitFor(() => expect(saveTailscaleCredential).toHaveBeenCalledWith("authKey", "tskey-auth-kABC-secret"));
    await waitFor(() => expect(input.value).toBe(""));

    fireEvent.click(await screen.findByTestId("tailscale-login"));
    await waitFor(() => expect(onConnected).toHaveBeenCalledTimes(1));
  });

  it("保存失败按原因提示，输入内容保留", async () => {
    vi.mocked(saveTailscaleCredential).mockResolvedValue({ value: null, error: { kind: "invalidCredential" } });
    renderControls("authKey");
    const input = (await screen.findByTestId("tailscale-credential-input")) as HTMLInputElement;
    fireEvent.change(input, { target: { value: "hunter2" } });
    fireEvent.click(screen.getByTestId("tailscale-credential-save"));
    await waitFor(() => expect(toastErr).toHaveBeenCalledTimes(1));
    expect(String(vi.mocked(toastErr).mock.calls[0][0])).toContain("tskey-auth-");
    expect(input.value).toBe("hunter2");
  });

  it("没有系统钥匙串：说明原因，不给输入框", async () => {
    vi.mocked(getTailscaleCredentialStatus).mockResolvedValue({ ...EMPTY, keychainAvailable: false });
    renderControls("authKey");
    expect(await screen.findByTestId("tailscale-keychain-unavailable")).toBeInTheDocument();
    expect(screen.queryByTestId("tailscale-credential-input")).not.toBeInTheDocument();
  });

  it("改回「不管理」后，以前存的密钥仍可清除", async () => {
    vi.mocked(getTailscaleCredentialStatus).mockResolvedValue({ ...EMPTY, apiTokenSaved: true });
    vi.mocked(clearTailscaleCredential).mockResolvedValue({ value: EMPTY, error: null });
    renderControls("none");
    const leftover = await screen.findByTestId("tailscale-leftover-apiToken");
    fireEvent.click(leftover.querySelector("button")!);
    await waitFor(() => expect(clearTailscaleCredential).toHaveBeenCalledWith("apiToken"));
    await waitFor(() => expect(screen.queryByTestId("tailscale-leftover-apiToken")).not.toBeInTheDocument());
  });

  it("API 令牌：查看 tailnet、开启 HTTPS、批准等待中的设备", async () => {
    vi.mocked(getTailscaleCredentialStatus).mockResolvedValue({ ...EMPTY, apiTokenSaved: true });
    const devices = [
      { id: "111", name: "mac.tail1.ts.net", hostname: "mac", os: "macOS", addresses: ["100.64.0.1"], user: "", authorized: true, lastSeen: null },
      { id: "222", name: "", hostname: "phone", os: "iOS", addresses: [], user: "", authorized: false, lastSeen: null },
    ];
    vi.mocked(getTailnetOverview).mockResolvedValue({ value: { devices, httpsEnabled: false }, error: null });
    vi.mocked(enableTailnetHttps).mockResolvedValue({ value: { devices, httpsEnabled: true }, error: null });
    vi.mocked(authorizeTailnetDevice).mockResolvedValue({
      value: { devices: devices.map((device) => ({ ...device, authorized: true })), httpsEnabled: true },
      error: null,
    });
    renderControls("api", { tailscale: RUNNING });

    // 打开页面不自动请求 tailnet，点了才查
    const load = await screen.findByTestId("tailnet-load");
    expect(getTailnetOverview).not.toHaveBeenCalled();
    fireEvent.click(load);
    expect(await screen.findByTestId("tailnet-device-111")).toHaveTextContent("mac.tail1.ts.net · macOS · 100.64.0.1");
    expect(within222()).toBeTruthy();

    fireEvent.click(screen.getByTestId("tailnet-enable-https"));
    await waitFor(() => expect(screen.queryByTestId("tailnet-enable-https")).not.toBeInTheDocument());

    fireEvent.click(within222()!);
    await waitFor(() => expect(authorizeTailnetDevice).toHaveBeenCalledWith("222"));
    await waitFor(() => expect(within222()).toBeNull());
  });

  it("令牌被拒绝时显示 HTTP 状态", async () => {
    vi.mocked(getTailscaleCredentialStatus).mockResolvedValue({ ...EMPTY, apiTokenSaved: true });
    vi.mocked(getTailnetOverview).mockResolvedValue({ value: null, error: { kind: "apiUnauthorized", status: 401 } });
    renderControls("api", { tailscale: RUNNING });
    fireEvent.click(await screen.findByTestId("tailnet-load"));
    await waitFor(() => expect(toastErr).toHaveBeenCalledTimes(1));
    expect(String(vi.mocked(toastErr).mock.calls[0][0])).toContain("401");
    expect(screen.queryByTestId("tailnet-https")).not.toBeInTheDocument();
  });
});

/** 待批准设备那一行的「批准」按钮；设备已批准后为 null。 */
function within222(): HTMLButtonElement | null {
  return screen.getByTestId("tailnet-device-222").querySelector("button");
}
