import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { formatRelativeTime, formatFullTime, formatSize } from "./format";

describe("formatRelativeTime", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    // 固定当前时间为 2025-01-15T12:00:00.000Z
    vi.setSystemTime(new Date("2025-01-15T12:00:00.000Z"));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it.each([
    // 时间差 < 60 秒返回 '刚刚'
    ["2025-01-15T12:00:00.000Z", "刚刚"],
    ["2025-01-15T11:59:01.000Z", "刚刚"],
    ["2025-01-15T11:59:30.000Z", "刚刚"],
    // 1-59 分钟返回 'X 分钟前'
    ["2025-01-15T11:59:00.000Z", "1 分钟前"],
    ["2025-01-15T11:30:00.000Z", "30 分钟前"],
    ["2025-01-15T11:01:00.000Z", "59 分钟前"],
    // 1-23 小时返回 'X 小时前'
    ["2025-01-15T11:00:00.000Z", "1 小时前"],
    ["2025-01-15T00:00:00.000Z", "12 小时前"],
    ["2025-01-14T13:00:00.000Z", "23 小时前"],
    // 1-6 天返回 'X 天前'
    ["2025-01-14T12:00:00.000Z", "1 天前"],
    ["2025-01-12T12:00:00.000Z", "3 天前"],
    ["2025-01-09T12:00:00.000Z", "6 天前"],
  ])("%s → %s", (iso, expected) => {
    expect(formatRelativeTime(iso)).toBe(expected);
  });

  it(">= 7 天返回 toLocaleDateString 格式", () => {
    const isoString = "2025-01-08T12:00:00.000Z";
    const expected = new Date(isoString).toLocaleDateString();
    expect(formatRelativeTime(isoString)).toBe(expected);
  });
});

describe("formatFullTime", () => {
  it("返回值与 Date.toLocaleString 一致", () => {
    const isoString = "2025-01-15T12:30:45.000Z";
    const expected = new Date(isoString).toLocaleString();
    expect(formatFullTime(isoString)).toBe(expected);
  });
});

describe("formatSize", () => {
  it.each([
    [0, "0 B"],
    // 小于 1024 字节显示 B
    [1, "1 B"],
    [512, "512 B"],
    [1023, "1023 B"],
    // 边界值 1024 显示 KB
    [1024, "1.0 KB"],
    // KB 范围
    [1536, "1.5 KB"],
    [1024 * 100, "100.0 KB"],
    [1024 * 1024 - 1, "1024.0 KB"],
    // 边界值 1048576 显示 MB
    [1048576, "1.0 MB"],
    // MB 范围
    [1048576 * 5, "5.0 MB"],
    [1048576 * 100, "100.0 MB"],
    [1024 * 1024 * 1024 - 1, "1024.0 MB"],
    // 边界值 1073741824 显示 GB
    [1073741824, "1.00 GB"],
    // GB 范围
    [1073741824 * 2.5, "2.50 GB"],
    [1073741824 * 10, "10.00 GB"],
  ])("%d → %s", (bytes, expected) => {
    expect(formatSize(bytes)).toBe(expected);
  });
});
