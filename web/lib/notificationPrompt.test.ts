import { describe, expect, it } from "vitest";
import { clampNotificationPrompt, NOTIFICATION_PROMPT_MAX_CHARS } from "./notificationPrompt";

describe("clampNotificationPrompt", () => {
  it("去首尾空白；空 / 空白返回 undefined", () => {
    expect(clampNotificationPrompt("  hi  ")).toBe("hi");
    expect(clampNotificationPrompt("   ")).toBeUndefined();
    expect(clampNotificationPrompt(null)).toBeUndefined();
  });

  it("按字符截断到上限并补省略号（不拆代理对）", () => {
    const emoji = "😀".repeat(NOTIFICATION_PROMPT_MAX_CHARS + 5);
    const clamped = clampNotificationPrompt(emoji) as string;
    expect(Array.from(clamped)).toHaveLength(NOTIFICATION_PROMPT_MAX_CHARS + 1);
    expect(clamped.endsWith("…")).toBe(true);
    expect(clampNotificationPrompt("a".repeat(NOTIFICATION_PROMPT_MAX_CHARS))).toHaveLength(NOTIFICATION_PROMPT_MAX_CHARS);
  });
});
