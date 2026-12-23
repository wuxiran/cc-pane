import "@/i18n";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { diskCleanupService } from "@/services/diskCleanupService";
import { useDiskCleanupStore } from "@/stores/useDiskCleanupStore";
import type { DiskArtifact, DiskCleanOutcome } from "@/types/diskCleanup";
import DiskCleanupSection from "./DiskCleanupSection";
import { artifactLabel, buildProjectViews, buildVolumeViews } from "./diskCleanupView";

vi.mock("@/services/diskCleanupService", () => ({
  diskCleanupService: { scan: vi.fn(), measure: vi.fn(), estimate: vi.fn(), clean: vi.fn(), volumes: vi.fn() },
}));

const GB = 1024 ** 3;
const DAY = 24 * 60 * 60 * 1000;
const service = vi.mocked(diskCleanupService);
const initial = useDiskCleanupStore.getState();
const tr = (key: string, options?: Record<string, unknown>) => String(i18n.t(`settings:diskCleanup.${key}` as "settings:diskCleanup.title", options as never));

const artifact = (path: string, extra: Partial<DiskArtifact> = {}): DiskArtifact => ({
  path, linkedFrom: null, location: "/code/app", tool: "Node", category: "dependencies",
  volume: "/", projectActiveMs: Date.now(), inUseBy: null, ...extra,
});

const OLD = artifact("/code/app-old/node_modules", { location: "/code/app-old", projectActiveMs: Date.now() - 60 * DAY });
const FRESH = artifact("/code/app/node_modules");
const BUSY = artifact("/ext/target", { tool: "Cargo", category: "build", volume: "/ext", inUseBy: "rustc", projectActiveMs: null });
const TINY = artifact("/code/app/.turbo", { category: "cache" });
const SIZES: Record<string, number> = { [OLD.path]: 2 * GB, [FRESH.path]: GB, [BUSY.path]: 9 * GB, [TINY.path]: 10 };

async function scanAndExpand() {
  const user = userEvent.setup();
  render(<DiskCleanupSection />);
  await user.click(screen.getByRole("button", { name: tr("scan") }));
  await waitFor(() => expect(useDiskCleanupStore.getState().phase).toBe("ready"));
  await user.click(within(screen.getByTestId("disk-project")).getByRole("button", { expanded: false }));
  return user;
}

describe("DiskCleanupSection", () => {
  beforeEach(() => {
    localStorage.clear();
    vi.clearAllMocks();
    act(() => useDiskCleanupStore.setState({ ...initial, folders: [] }, true));
    const volumes = [
      { mount: "/", name: "Mac", totalBytes: 100 * GB, availableBytes: 5 * GB },
      { mount: "/ext", name: "Ext", totalBytes: 100 * GB, availableBytes: 50 * GB },
      { mount: "/other", name: "Other", totalBytes: GB, availableBytes: GB },
    ];
    service.scan.mockResolvedValue({
      projects: [{ path: "/code/app", name: "app", shared: false, artifacts: [TINY, FRESH, OLD, BUSY] }],
      volumes,
    });
    service.measure.mockImplementation(async (path) => ({ sizeBytes: SIZES[path], sharedBytes: 0, modifiedMs: null, kept: [] }));
    service.estimate.mockImplementation(async (groups) => groups.map((paths) => paths.reduce((total, path) => total + SIZES[path], 0)));
    service.volumes.mockResolvedValue(volumes);
  });

  it("扫描后默认什么都不勾，过小的不列，正在使用的不能勾", async () => {
    await scanAndExpand();
    const boxes = screen.getAllByRole("checkbox");
    expect(boxes).toHaveLength(4); // 项目 + 三个目录
    expect(boxes.every((box) => !(box as HTMLInputElement).matches("[data-state=checked]"))).toBe(true);
    expect(screen.getByRole("checkbox", { name: tr("selectFolder", { path: BUSY.path }) })).toBeDisabled();
    expect(screen.getByRole("button", { name: tr("clean") })).toBeDisabled();
    expect(screen.queryByText(/\.turbo/)).toBeNull();
  });

  it("选中 30 天没动过的，确认之后才删除", async () => {
    service.clean.mockResolvedValue({ status: "cleaned", freedBytes: 2 * GB });
    const user = await scanAndExpand();
    await user.click(screen.getByRole("button", { name: tr("selectStale", { size: "2.00 GB" }) }));
    expect(Object.keys(useDiskCleanupStore.getState().selected)).toEqual([OLD.path]);
    await user.click(screen.getByRole("button", { name: tr("clean") }));
    expect(service.clean).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: tr("confirm") }));
    await screen.findByText(tr("freed", { size: "2.00 GB" }));
    expect(service.clean.mock.calls).toEqual([[OLD.path]]);
    expect(screen.queryByText(/app-old/)).toBeNull();
  });

  it("勾选整个项目会跳过正在使用的；清理失败时写明原因并保留该行", async () => {
    service.clean.mockImplementation(async (path): Promise<DiskCleanOutcome> =>
      path === FRESH.path ? { status: "inUse", process: "node" } : { status: "failed", detail: "Permission denied" });
    const user = await scanAndExpand();
    const project = screen.getByRole("checkbox", { name: tr("selectProject", { name: "app" }) });
    await user.click(project);
    expect(Object.keys(useDiskCleanupStore.getState().selected).sort()).toEqual([OLD.path, FRESH.path].sort());
    expect(project).toBePartiallyChecked();
    await user.click(project);
    expect(useDiskCleanupStore.getState().selected).toEqual({});
    await user.click(project);
    await user.click(screen.getByRole("button", { name: tr("clean") }));
    await user.click(await screen.findByRole("button", { name: tr("confirm") }));
    const alert = await screen.findByRole("alert");
    await waitFor(() => expect(alert).toHaveTextContent("Permission denied"));
    expect(alert).toHaveTextContent(tr("inUse", { process: "node" }));
    expect(useDiskCleanupStore.getState().projects[0].artifacts).toHaveLength(4);
    expect(screen.getByText(tr("freed", { size: "0 B" }))).toBeInTheDocument();
  });

  it("和别处共用的部分单独写明；一起选中时按能腾出的合计；清掉一处后剩下的重新算", async () => {
    // OLD 和 FRESH 共用 4 GB：单独删都腾不出来，一起删才行。
    let left = 2;
    const freed = (paths: string[]) => paths.reduce((total, path) => total + SIZES[path], 0)
      + (left > 0 && [OLD.path, FRESH.path].filter((path) => paths.includes(path)).length === left ? 4 * GB : 0);
    service.measure.mockImplementation(async (path) => ({
      sizeBytes: SIZES[path], sharedBytes: path === BUSY.path || path === TINY.path ? 0 : 4 * GB, modifiedMs: null, kept: [],
    }));
    service.estimate.mockImplementation(async (groups) => groups.map(freed));
    service.clean.mockImplementation(async () => { left = 1; return { status: "cleaned", freedBytes: 2 * GB }; });
    const user = await scanAndExpand();
    expect(screen.getAllByText(tr("shared", { size: "4.00 GB" }))).toHaveLength(2);
    await user.click(screen.getByRole("checkbox", { name: tr("selectProject", { name: "app" }) }));
    expect(await screen.findByText(tr("selected", { count: 2, size: "7.00 GB" }))).toBeInTheDocument();
    await user.click(screen.getByRole("checkbox", { name: tr("selectFolder", { path: "node_modules" }) }));
    expect(await screen.findByText(tr("selected", { count: 1, size: "2.00 GB" }))).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: tr("clean") }));
    await user.click(await screen.findByRole("button", { name: tr("confirm") }));
    await screen.findByText(tr("freed", { size: "2.00 GB" }));
    expect(useDiskCleanupStore.getState().usage[FRESH.path]).toMatchObject({ sizeBytes: 5 * GB, sharedBytes: 0 });
    expect(screen.queryByText(tr("shared", { size: "4.00 GB" }))).toBeNull();
  });

  it("按磁盘分开统计，不列没有垃圾的磁盘", () => {
    const usage = Object.fromEntries(Object.entries(SIZES).map(([path, sizeBytes]) => [path, { sizeBytes, sharedBytes: 0, modifiedMs: null, kept: [] }]));
    const projects = buildProjectViews([{ path: "/code/app", name: "app", shared: false, artifacts: [OLD, FRESH, BUSY] }], usage, {});
    const volume = (mount: string) => ({ mount, name: mount, totalBytes: GB, availableBytes: 0 });
    expect(buildVolumeViews([volume("/"), volume("/ext"), volume("/none")], projects)
      .map(({ mount, reclaimableBytes }) => [mount, reclaimableBytes / GB])).toEqual([["/", 3], ["/ext", 9]]);
  });

  it("目录标签：主仓库写相对路径，worktree 带名字，仓库外写完整路径", () => {
    const project = { path: "/code/app", name: "app", shared: false, artifacts: [] };
    expect(artifactLabel(FRESH, project)).toBe("node_modules");
    expect(artifactLabel(OLD, project)).toBe("app-old / node_modules");
    expect(artifactLabel(artifact("/code/app-target"), project)).toBe("/code/app-target");
  });

  it("扫描出错时显示原因，可以重试", async () => {
    service.scan.mockRejectedValueOnce(new Error("disk offline"));
    const user = userEvent.setup();
    render(<DiskCleanupSection />);
    await user.click(screen.getByRole("button", { name: tr("scan") }));
    expect(await screen.findByRole("alert")).toHaveTextContent("disk offline");
    expect(screen.getByRole("button", { name: tr("scan") })).toBeEnabled();
  });
});
