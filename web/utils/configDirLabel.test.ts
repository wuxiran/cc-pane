import { describe, expect, it } from "vitest";
import { compactConfigDir, homeRelativePath } from "./configDirLabel";

describe("configDirLabel", () => {
  it("replaces the home directory on each platform", () => {
    expect(homeRelativePath("/Users/me/.claude")).toBe("~/.claude");
    expect(homeRelativePath("/home/me/.codex")).toBe("~/.codex");
    expect(homeRelativePath("C:\\Users\\me\\.claude")).toBe("~\\.claude");
    expect(homeRelativePath("/opt/tool")).toBe("/opt/tool");
  });

  it("keeps the first level and the account part of deep paths", () => {
    expect(compactConfigDir("/Users/me/.claude")).toBe("~/.claude");
    expect(compactConfigDir("/Users/me/.wrap/claude/accounts/work/config")).toBe("~/.wrap/…/work/config");
  });
});
