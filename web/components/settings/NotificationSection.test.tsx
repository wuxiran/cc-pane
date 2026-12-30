import "@/i18n";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { NotificationSettings } from "@/types";
import NotificationSection from "./NotificationSection";

function createValue(overrides: Partial<NotificationSettings> = {}): NotificationSettings {
  return {
    enabled: true,
    onExit: false,
    onWaitingInput: true,
    onlyWhenUnfocused: false,
    onComplete: true,
    delivery: "popup",
    completeAction: "card",
    popupFollowDesktop: false,
    ...overrides,
  };
}

describe("NotificationSection", () => {
  it("renders six switches reflecting the current value", () => {
    render(<NotificationSection value={createValue({ onComplete: false })} onChange={vi.fn()} />);

    const switches = screen.getAllByRole("switch");
    expect(switches).toHaveLength(6);
    expect(switches[0]).toBeChecked(); // enabled
    expect(switches[1]).not.toBeChecked(); // popupFollowDesktop
    expect(switches[2]).not.toBeChecked(); // onComplete
    expect(switches[3]).not.toBeChecked(); // onExit
    expect(switches[4]).toBeChecked(); // onWaitingInput
    expect(switches[5]).not.toBeChecked(); // onlyWhenUnfocused
  });

  it.each<[number, keyof NotificationSettings]>([
    [0, "enabled"],
    [1, "popupFollowDesktop"],
    [2, "onComplete"],
    [3, "onExit"],
  ])("emits an immutable update when toggling switch %i (%s)", async (index, key) => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const value = createValue();
    const before = value[key];
    render(<NotificationSection value={value} onChange={onChange} />);

    await user.click(screen.getAllByRole("switch")[index]);

    expect(onChange).toHaveBeenCalledWith({ ...value, [key]: !before });
    // 原对象不被修改
    expect(value[key]).toBe(before);
  });

  it("shows delivery and completion action with card window / card as defaults", () => {
    render(<NotificationSection value={createValue()} onChange={vi.fn()} />);

    expect(screen.getByRole("combobox", { name: "通知方式" })).toHaveTextContent("独立卡片窗口");
    expect(screen.getByRole("combobox", { name: "完成时" })).toHaveTextContent("只弹卡片");
  });

  it("switches delivery mode", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<NotificationSection value={createValue()} onChange={onChange} />);

    await user.click(screen.getByRole("combobox", { name: "通知方式" }));
    expect(screen.getAllByRole("option")).toHaveLength(3);
    await user.click(screen.getByRole("option", { name: "两者都要" }));

    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ delivery: "both" }));
  });

  it("switches completion action to popping out the terminal", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<NotificationSection value={createValue()} onChange={onChange} />);

    await user.click(screen.getByRole("combobox", { name: "完成时" }));
    await user.click(screen.getByRole("option", { name: "直接弹出终端窗口" }));

    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ completeAction: "popOutTerminal" }));
  });

  it("disables the completion action when only system notifications are used", () => {
    render(<NotificationSection value={createValue({ delivery: "system" })} onChange={vi.fn()} />);

    expect(screen.getByRole("combobox", { name: "完成时" })).toBeDisabled();
    expect(screen.getByRole("switch", { name: "卡片跟随我切换桌面" })).toBeDisabled();
    expect(screen.getByRole("combobox", { name: "通知方式" })).not.toBeDisabled();
  });

  it("disables sub options when notifications are disabled", () => {
    render(<NotificationSection value={createValue({ enabled: false })} onChange={vi.fn()} />);

    const switches = screen.getAllByRole("switch");
    expect(switches[0]).not.toBeDisabled();
    for (const control of switches.slice(1)) expect(control).toBeDisabled();
    expect(screen.getByRole("combobox", { name: "通知方式" })).toBeDisabled();
    expect(screen.getByRole("combobox", { name: "完成时" })).toBeDisabled();
  });
});
