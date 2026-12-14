import "@/i18n";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { closeSheet, createSheet, emptyBook } from "@/lib/workbench/canvasBook";
import { CanvasTabs } from "./CanvasTabs";

function setup(book = createSheet(emptyBook(), "iOS 发版", [], "cv-1")) {
  const handlers = {
    onSwitch: vi.fn(),
    onCreate: vi.fn(() => "cv-new"),
    onRename: vi.fn(),
    onClose: vi.fn(),
    onRestore: vi.fn(),
  };
  render(<CanvasTabs book={book} {...handlers} />);
  return handlers;
}

describe("CanvasTabs", () => {
  it("「全部任务」固定第一位、没有关闭按钮；自定义画布可切换、可关闭", () => {
    const handlers = setup();
    const tabs = screen.getAllByRole("tab");
    expect(tabs).toHaveLength(2);
    expect(tabs[0]).toHaveTextContent("全部任务");
    expect(tabs[1]).toHaveTextContent("iOS 发版");
    expect(screen.getByTestId("workbench-canvas-tab-cv-1")).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByTestId("workbench-canvas-close-all")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("workbench-canvas-tab-all"));
    expect(handlers.onSwitch).toHaveBeenCalledWith("all");
    fireEvent.click(screen.getByTestId("workbench-canvas-close-cv-1"));
    expect(handlers.onClose).toHaveBeenCalledWith("cv-1");
  });

  it("双击改名，回车确认", () => {
    const handlers = setup();
    fireEvent.doubleClick(screen.getByTestId("workbench-canvas-tab-cv-1"));
    const input = screen.getByDisplayValue("iOS 发版");
    fireEvent.change(input, { target: { value: "本周重点" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(handlers.onRename).toHaveBeenCalledWith("cv-1", "本周重点");
  });

  it("「+」菜单：新建画布后直接进入改名；回收站里的可恢复", async () => {
    const book = closeSheet(createSheet(emptyBook(), "旧画布", [], "old"), "old");
    const handlers = setup(book);
    fireEvent.pointerDown(screen.getByTestId("workbench-canvas-add"), { button: 0, ctrlKey: false });
    expect(await screen.findByText("回收站")).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(screen.getByText("恢复「旧画布」"));
    });
    expect(handlers.onRestore).toHaveBeenCalledWith("old");

    fireEvent.pointerDown(screen.getByTestId("workbench-canvas-add"), { button: 0, ctrlKey: false });
    await act(async () => {
      fireEvent.click(await screen.findByText("新建画布"));
    });
    expect(handlers.onCreate).toHaveBeenCalledWith("画布 1");
  });
});
