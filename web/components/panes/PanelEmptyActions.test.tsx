import "@/i18n";
import "@/stores"; // 先完整初始化 stores barrel，避开 services ↔ stores 的循环导入
import { render, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { historyService } from "@/services";
import { usePanesStore, useWorkspacesStore } from "@/stores";
import PanelEmptyActions from "./PanelEmptyActions";

function bindCurrentLayout(workspaceName: string | undefined) {
  const state = usePanesStore.getState();
  usePanesStore.setState({
    layouts: state.layouts.map((layout) =>
      layout.id === state.currentLayoutId ? { ...layout, workspaceName } : layout,
    ),
  });
}

beforeEach(() => {
  vi.restoreAllMocks();
  vi.spyOn(historyService, "list").mockResolvedValue([]);
  useWorkspacesStore.setState({ workspaces: [], loading: false });
});

describe("PanelEmptyActions", () => {
  it("布局绑了工作空间但列表还没加载（侧栏收起）时补加载一次", async () => {
    const load = vi.fn().mockResolvedValue(undefined);
    useWorkspacesStore.setState({ load });
    bindCurrentLayout("erp-workspace");

    render(<PanelEmptyActions />);

    await waitFor(() => expect(load).toHaveBeenCalledTimes(1));
  });

  it("没有绑定时不去加载工作空间", async () => {
    const load = vi.fn().mockResolvedValue(undefined);
    useWorkspacesStore.setState({ load });
    bindCurrentLayout(undefined);

    render(<PanelEmptyActions />);

    await waitFor(() => expect(historyService.list).toHaveBeenCalled());
    expect(load).not.toHaveBeenCalled();
  });
});
