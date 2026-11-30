import { describe, expect, it } from "vitest";
import { isMacProtectedPath } from "./macPrivacy";

describe("isMacProtectedPath", () => {
  it("matches TCC-protected folders and volumes", () => {
    expect(isMacProtectedPath("/Users/a/Desktop")).toBe(true);
    expect(isMacProtectedPath("/Users/a/Documents/repo/")).toBe(true);
    expect(isMacProtectedPath("/Users/a/Downloads/x")).toBe(true);
    expect(isMacProtectedPath("/Users/a/Library/Mobile Documents/com~apple~CloudDocs/p")).toBe(true);
    expect(isMacProtectedPath("/Volumes/USB/proj")).toBe(true);
  });

  it("ignores ordinary paths and look-alike names", () => {
    expect(isMacProtectedPath("/Users/a/workspace/repo")).toBe(false);
    expect(isMacProtectedPath("/Users/a/DesktopApps")).toBe(false);
    expect(isMacProtectedPath("/Volumes")).toBe(false);
    expect(isMacProtectedPath("C:\\Users\\a\\Desktop")).toBe(false);
  });
});
