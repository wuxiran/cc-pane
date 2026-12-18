import "@/i18n";
import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "@/components/ui/toast";
import type { ShortcutSettings } from "@/types";
import ShortcutsSection from "./ShortcutsSection";

vi.mock("@/components/ui/toast", () => ({
  toast: {
    warning: vi.fn(),
  },
}));

function createValue(bindings: Record<string, string>): ShortcutSettings {
  return { bindings };
}

function editingButton() {
  return screen.getByRole("button", { name: /按下新快捷键|Press new shortcut/ });
}

describe("ShortcutsSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    Object.defineProperty(window.navigator, "platform", {
      value: "Win32",
      configurable: true,
    });
  });

  it("renders one row per binding with its formatted combo", () => {
    render(
      <ShortcutsSection
        value={createValue({ "new-tab": "Ctrl+T", "close-tab": "Ctrl+W" })}
        onChange={vi.fn()}
      />,
    );

    expect(screen.getByRole("button", { name: "Ctrl+T" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Ctrl+W" })).toBeInTheDocument();
  });

  it("rebinds a shortcut after clicking its combo and pressing a new key", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <ShortcutsSection value={createValue({ "new-tab": "Ctrl+T" })} onChange={onChange} />,
    );

    await user.click(screen.getByRole("button", { name: "Ctrl+T" }));
    fireEvent.keyDown(editingButton(), { key: "n", ctrlKey: true, shiftKey: true });

    expect(onChange).toHaveBeenCalledWith({ bindings: { "new-tab": "Ctrl+Shift+N" } });
  });

  it("cancels editing with Escape without emitting a change", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <ShortcutsSection value={createValue({ "new-tab": "Ctrl+T" })} onChange={onChange} />,
    );

    await user.click(screen.getByRole("button", { name: "Ctrl+T" }));
    fireEvent.keyDown(editingButton(), { key: "Escape" });

    expect(onChange).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Ctrl+T" })).toBeInTheDocument();
  });

  it("warns and keeps editing when the new combo conflicts with another action", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <ShortcutsSection
        value={createValue({ "new-tab": "Ctrl+T", "close-tab": "Ctrl+W" })}
        onChange={onChange}
      />,
    );

    await user.click(screen.getByRole("button", { name: "Ctrl+T" }));
    fireEvent.keyDown(screen.getByRole("button", { name: "Ctrl+W" }), {
      key: "w",
      ctrlKey: true,
    });

    expect(toast.warning).toHaveBeenCalled();
    expect(onChange).not.toHaveBeenCalled();
  });

  it("ignores key presses when no binding is being edited", () => {
    const onChange = vi.fn();
    render(
      <ShortcutsSection value={createValue({ "new-tab": "Ctrl+T" })} onChange={onChange} />,
    );

    fireEvent.keyDown(screen.getByRole("button", { name: "Ctrl+T" }), {
      key: "x",
      ctrlKey: true,
    });

    expect(onChange).not.toHaveBeenCalled();
  });

  it("labels switch-tab-N and switch-layout-N rows with their index", () => {
    render(
      <ShortcutsSection
        value={createValue({ "switch-tab-3": "Ctrl+3", "switch-layout-2": "Alt+2" })}
        onChange={vi.fn()}
      />,
    );

    // 参数化文案里必须包含序号
    expect(screen.getByText(/^(切换到标签|Switch to Tab) 3$/)).toBeInTheDocument();
    expect(screen.getByText(/^(切换到布局|Switch to Layout) 2$/)).toBeInTheDocument();
  });

  it("clears a binding to an empty string via the clear button", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <ShortcutsSection value={createValue({ "copy-ccp-id": "F1", "new-tab": "Ctrl+T" })} onChange={onChange} />,
    );

    await user.click(screen.getByRole("button", { name: /CCP/ }));

    expect(onChange).toHaveBeenCalledWith({ bindings: { "copy-ccp-id": "", "new-tab": "Ctrl+T" } });
  });

  it("renders unbound default actions as settable rows", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    // copy-ccp-id 已解绑（空串）；toggle-sidebar 在老配置里缺键
    render(
      <ShortcutsSection value={createValue({ "copy-ccp-id": "", "new-tab": "Ctrl+T" })} onChange={onChange} />,
    );

    const unbound = screen.getAllByRole("button", { name: /^(未设置|Not set)$/ });
    expect(unbound.length).toBeGreaterThan(1);
    // 解绑的动作没有清除按钮
    expect(screen.queryByRole("button", { name: /CCP/ })).not.toBeInTheDocument();

    await user.click(within(screen.getByTestId("shortcut-row-copy-ccp-id")).getByRole("button"));
    fireEvent.keyDown(editingButton(), { key: "F2" });

    expect(onChange).toHaveBeenCalledWith({ bindings: { "copy-ccp-id": "F2", "new-tab": "Ctrl+T" } });
  });

  it("后退 / 前进按平台显示固定键位（Windows：Alt+← / Alt+→）", () => {
    render(<ShortcutsSection value={createValue({})} onChange={vi.fn()} />);
    expect(within(screen.getByTestId("shortcut-row-nav-back")).getByText("Alt+Left")).toBeInTheDocument();
    expect(within(screen.getByTestId("shortcut-row-nav-forward")).getByText("Alt+Right")).toBeInTheDocument();
  });

  it("后退 / 前进在 macOS 上显示 ⌘[ / ⌘]", () => {
    Object.defineProperty(window.navigator, "platform", { value: "MacIntel", configurable: true });
    render(<ShortcutsSection value={createValue({})} onChange={vi.fn()} />);
    expect(within(screen.getByTestId("shortcut-row-nav-back")).getByText("⌘[")).toBeInTheDocument();
    expect(within(screen.getByTestId("shortcut-row-nav-forward")).getByText("⌘]")).toBeInTheDocument();
  });
});
