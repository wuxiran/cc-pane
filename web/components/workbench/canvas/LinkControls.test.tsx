import "@/i18n";
import i18n from "@/i18n";
import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { ContextMenu, ContextMenuTrigger } from "@/components/ui/context-menu";
import { LinkContextMenu, LinkKindPopover } from "./LinkControls";
import { linkErrorText } from "./useCanvasLinks";

beforeAll(async () => {
  await i18n.changeLanguage("zh-CN");
});

describe("LinkKindPopover", () => {
  it("连好后选种类：默认聚焦流程，点父子交出 parent，Esc 取消", async () => {
    const onPick = vi.fn();
    const onCancel = vi.fn();
    render(<LinkKindPopover pending={{ from: "a", to: "b", x: 400, y: 100 }} onPick={onPick} onCancel={onCancel} />);
    const popover = screen.getByTestId("workbench-link-kind");
    expect(document.activeElement?.getAttribute("data-kind")).toBe("flow");
    await userEvent.click(popover.querySelector('[data-kind="parent"]')!);
    expect(onPick).toHaveBeenCalledWith("parent");
    fireEvent.keyDown(popover, { key: "Escape" });
    expect(onCancel).toHaveBeenCalled();
  });
});

describe("LinkContextMenu", () => {
  it("右键线：删除 / 改为另外两种", async () => {
    const onDelete = vi.fn();
    const onChangeKind = vi.fn();
    render(
      <ContextMenu>
        <ContextMenuTrigger>
          <div data-testid="trigger">edge</div>
        </ContextMenuTrigger>
        <LinkContextMenu link={{ linkId: "wl-1", kind: "flow" }} onDelete={onDelete} onChangeKind={onChangeKind} />
      </ContextMenu>,
    );
    fireEvent.contextMenu(screen.getByTestId("trigger"));
    const menu = await screen.findByTestId("workbench-link-menu");
    expect(menu.textContent).not.toContain("改为流程");
    await userEvent.click(screen.getByText("改为关联"));
    expect(onChangeKind).toHaveBeenCalledWith("wl-1", "related");
    fireEvent.contextMenu(screen.getByTestId("trigger"));
    await userEvent.click(await screen.findByText("删除连线"));
    expect(onDelete).toHaveBeenCalledWith("wl-1");
  });
});

describe("linkErrorText", () => {
  it("后端错误码换成本地化文案，未知错误带原文", () => {
    expect(linkErrorText({ code: "WORKBENCH_LINK_CYCLE", message: "cycle" })).toBe("流程连线不能成环");
    expect(linkErrorText({ code: "X", message: "boom" })).toContain("boom");
    expect(linkErrorText(new Error("oops"))).toContain("oops");
  });
});
