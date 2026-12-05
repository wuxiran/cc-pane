import "@/i18n";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Update } from "@tauri-apps/plugin-updater";
import type { UpdateInstallProgress } from "@/services/updaterService";
import { useUpdateDialogStore } from "@/stores";
import UpdateDialog from "./UpdateDialog";
import { parseReleaseHighlights, releasePageUrl } from "./releaseHighlights";

const busyMocks = vi.hoisted(() => ({ hasBusySessions: vi.fn(() => false) }));
const updaterMocks = vi.hoisted(() => ({
  downloadAndInstallUpdate: vi.fn(async (
    _update: unknown,
    _onProgress?: (progress: UpdateInstallProgress) => void,
  ) => undefined),
  getUpdateErrorHint: vi.fn(() => ""),
}));
const openerMocks = vi.hoisted(() => ({ openUrl: vi.fn(async () => undefined) }));

vi.mock("@/lib/interruptGate", () => ({ hasBusySessions: busyMocks.hasBusySessions }));
vi.mock("@/services/updaterService", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/updaterService")>()),
  ...updaterMocks,
}));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn(async () => "0.13.7") }));
vi.mock("@tauri-apps/plugin-opener", () => openerMocks);

const RELEASE_BODY = [
  "几条主线：iPhone 客户端大幅升级；新增原生 Android 客户端；界面插件系统。",
  "",
  "### 新增",
  "",
  "- **iPhone 终端「阅读排版」**：手机按自己的屏幕宽度重新折行。",
  "  - 打开会话先显示最近内容（子条目不该出现）。",
  "- **iPhone 复制与上传**：长按复制一行。",
  "- **iPhone 发送队列与断线续传**：CLI 正忙时消息排队。",
  "- **iPhone 会话管理**：做完未读、置顶。",
  "",
  "### 改进",
  "",
  "- **MCP 和技能注入更克制**：Gemini 用会话级配置文件。",
  "- iPhone 开启 ProMotion 120Hz。",
  "",
  "### 修复",
  "",
  "- **运行配置改了不生效**：常驻后台服务会自动读到最新的运行配置。",
  "",
  "---",
  "",
  "## macOS 安装说明",
  "",
  "- **首次打开提示已损坏**：执行 `xattr -cr /Applications/CC-Panes.app`",
].join("\n");

function createUpdate(overrides: Partial<Update> = {}): Update {
  return { version: "0.13.8", body: RELEASE_BODY, ...overrides } as Update;
}

function openDialog(update = createUpdate(), busy = false) {
  let pending!: Promise<void>;
  act(() => {
    pending = useUpdateDialogStore.getState().show(update, busy);
  });
  return pending;
}

describe("parseReleaseHighlights", () => {
  it("取摘要段与各分区前几条粗体导语，不含安装说明与子条目", () => {
    const result = parseReleaseHighlights(RELEASE_BODY);

    expect(result.summary).toBe("几条主线：iPhone 客户端大幅升级；新增原生 Android 客户端；界面插件系统。");
    expect(result.sections).toEqual([
      {
        kind: "added",
        items: ["iPhone 终端「阅读排版」", "iPhone 复制与上传", "iPhone 发送队列与断线续传"],
        total: 4,
      },
      { kind: "improved", items: ["MCP 和技能注入更克制", "iPhone 开启 ProMotion 120Hz"], total: 2 },
      { kind: "fixed", items: ["运行配置改了不生效"], total: 1 },
    ]);
    expect(JSON.stringify(result)).not.toContain("xattr");
    expect(JSON.stringify(result)).not.toContain("子条目");
  });

  it("识别英文标题并容忍空正文", () => {
    const result = parseReleaseHighlights("Summary.\n\n### Fixed\n\n- **Crash on start**: fixed.\n\n### Added\n\n- **New thing**");
    expect(result.sections.map((s) => s.kind)).toEqual(["added", "fixed"]);
    expect(result.sections[1]?.items).toEqual(["Crash on start"]);
    expect(parseReleaseHighlights(null)).toEqual({ summary: "", sections: [] });
  });

  it("拼出对应 tag 的发布页地址", () => {
    expect(releasePageUrl("0.13.8")).toBe("https://github.com/wuxiran/cc-pane/releases/tag/v0.13.8");
    expect(releasePageUrl("v0.13.8")).toBe("https://github.com/wuxiran/cc-pane/releases/tag/v0.13.8");
  });
});

describe("UpdateDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    busyMocks.hasBusySessions.mockReturnValue(false);
    useUpdateDialogStore.setState({ mounted: false, open: false, update: null, busy: false, onClosed: null });
    window.__TAURI_INTERNALS__ = {};
  });

  it("挂载时登记到 store，卸载时撤销", () => {
    const { unmount } = render(<UpdateDialog />);
    expect(useUpdateDialogStore.getState().mounted).toBe(true);
    unmount();
    expect(useUpdateDialogStore.getState().mounted).toBe(false);
  });

  it("确认态：版本号、当前版本、分区亮点与完整说明链接", async () => {
    const user = userEvent.setup();
    render(<UpdateDialog />);
    openDialog();

    expect(await screen.findByText("新版本 v0.13.8")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByText(/当前 v0\.13\.7/)).toBeInTheDocument());
    expect(screen.getByText("新增")).toBeInTheDocument();
    expect(screen.getByText("改进")).toBeInTheDocument();
    expect(screen.getByText("修复")).toBeInTheDocument();
    expect(screen.getByText("iPhone 复制与上传")).toBeInTheDocument();
    expect(screen.getByText("另有 1 项")).toBeInTheDocument();
    expect(screen.queryByText(/xattr/)).not.toBeInTheDocument();
    expect(screen.queryByText(/\*\*/)).not.toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /完整更新说明/ }));
    expect(openerMocks.openUrl).toHaveBeenCalledWith("https://github.com/wuxiran/cc-pane/releases/tag/v0.13.8");
  });

  it("有会话在忙时显示中断警告", async () => {
    render(<UpdateDialog />);
    openDialog(createUpdate(), true);

    expect(await screen.findByRole("alert")).toHaveTextContent("当前有会话正在运行");
  });

  it("打开后才开始忙：第一次点立即更新只亮警告，第二次才安装", async () => {
    const user = userEvent.setup();
    render(<UpdateDialog />);
    openDialog();
    busyMocks.hasBusySessions.mockReturnValue(true);

    await user.click(await screen.findByRole("button", { name: /立即更新/ }));
    expect(screen.getByRole("alert")).toBeInTheDocument();
    expect(updaterMocks.downloadAndInstallUpdate).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: /立即更新/ }));
    expect(updaterMocks.downloadAndInstallUpdate).toHaveBeenCalledOnce();
  });

  it("「稍后」关闭弹框并结束等待", async () => {
    const user = userEvent.setup();
    render(<UpdateDialog />);
    const pending = openDialog();

    await user.click(await screen.findByRole("button", { name: "稍后" }));

    await expect(pending).resolves.toBeUndefined();
    expect(useUpdateDialogStore.getState().open).toBe(false);
  });

  it("立即更新后在同一弹框里显示下载进度、安装与重启", async () => {
    const user = userEvent.setup();
    let report!: (progress: UpdateInstallProgress) => void;
    let finish!: () => void;
    updaterMocks.downloadAndInstallUpdate.mockImplementationOnce((_update, onProgress) => {
      report = onProgress!;
      return new Promise<undefined>((resolve) => {
        finish = () => resolve(undefined);
      });
    });
    const update = createUpdate();
    render(<UpdateDialog />);
    openDialog(update);

    await user.click(await screen.findByRole("button", { name: /立即更新/ }));
    expect(updaterMocks.downloadAndInstallUpdate).toHaveBeenCalledWith(update, expect.any(Function));
    expect(screen.getByText("正在准备下载...")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "稍后" })).not.toBeInTheDocument();

    act(() => report({ phase: "downloading", downloadedBytes: 21 * 1024 * 1024, totalBytes: 42 * 1024 * 1024, percent: 50 }));
    expect(screen.getByText("正在下载更新")).toBeInTheDocument();
    expect(screen.getByText("50%")).toBeInTheDocument();
    expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "50");
    expect(screen.getByText(/21\.0 \/ 42\.0/)).toBeInTheDocument();

    act(() => report({ phase: "installing", downloadedBytes: 1, totalBytes: 1, percent: 100 }));
    expect(screen.getByText("下载完成，正在安装...")).toBeInTheDocument();

    act(() => report({ phase: "relaunching", downloadedBytes: 1, totalBytes: 1, percent: 100 }));
    expect(screen.getByText("安装完成，正在重启...")).toBeInTheDocument();

    // 下载安装中按 Esc 不关
    await user.keyboard("{Escape}");
    expect(useUpdateDialogStore.getState().open).toBe(true);
    await act(async () => finish());
  });

  it("失败时在弹框里显示错误与提示，可重试", async () => {
    const user = userEvent.setup();
    updaterMocks.downloadAndInstallUpdate.mockRejectedValueOnce(new Error("request timed out"));
    updaterMocks.getUpdateErrorHint.mockReturnValueOnce("\n\n提示：请检查代理");
    render(<UpdateDialog />);
    openDialog();

    await user.click(await screen.findByRole("button", { name: /立即更新/ }));

    expect(await screen.findByText("更新失败")).toBeInTheDocument();
    expect(screen.getByText(/request timed out/)).toHaveTextContent("提示：请检查代理");

    await user.click(screen.getByRole("button", { name: /重试/ }));
    expect(updaterMocks.downloadAndInstallUpdate).toHaveBeenCalledTimes(2);
  });
});
