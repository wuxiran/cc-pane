import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { SENSITIVE_MASK } from "@/lib/sensitiveText";
import { useSettingsStore } from "@/stores";
import { createTestSettings } from "@/test/utils/testData";
import { DEFAULT_PRIVACY_SETTINGS } from "@/types/settings";
import SensitiveText from "./SensitiveText";

function setHideAccounts(hideAccounts: boolean) {
  useSettingsStore.setState({
    settings: createTestSettings({ privacy: { ...DEFAULT_PRIVACY_SETTINGS, hideAccounts } }),
  });
}

describe("SensitiveText", () => {
  afterEach(() => {
    useSettingsStore.setState({ settings: null } as never);
  });

  it("开关关着（默认）原样显示", () => {
    setHideAccounts(false);
    render(<SensitiveText value="alice@example.com" />);
    expect(screen.getByText("alice@example.com")).not.toHaveAttribute("data-sensitive");
  });

  it("设置没加载时按关处理", () => {
    render(<SensitiveText value="工作号" />);
    expect(screen.getByText("工作号")).toBeInTheDocument();
  });

  it("开着时原文不进 DOM（悬停、复制都拿不到）", () => {
    setHideAccounts(true);
    const { container } = render(<SensitiveText value="alice@example.com" />);
    expect(container.innerHTML).not.toContain("alice");
    expect(screen.getByText(SENSITIVE_MASK)).toHaveAttribute("data-sensitive", "masked");
  });

  it("URL 只遮域名", () => {
    setHideAccounts(true);
    const { container } = render(<SensitiveText kind="url" value="https://relay.example.com/v1" />);
    expect(container.textContent).toBe(`https://${SENSITIVE_MASK}/v1`);
    expect(container.innerHTML).not.toContain("relay.example.com");
  });
});
