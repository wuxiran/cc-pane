import { describe, expect, it } from "vitest";
import { getCliInstallHint } from "@/components/panes/terminalCliInstallHint";
import { AGENT_CATALOG } from "@/components/home/agentCatalog";
import { YOLO_INHERENT_CLI_TOOLS } from "@/components/launcher/launcherModel";
import { PROVIDER_TYPE_META } from "@/types/provider";
import { KNOWN_CLI_TOOLS } from "@/types/terminal";
import { CLI_DESCRIPTORS, cliDescriptorFor } from "./cliDescriptors";

describe("cliDescriptors", () => {
  it("与 KNOWN_CLI_TOOLS 一一对应", () => {
    expect(Object.keys(CLI_DESCRIPTORS).sort()).toEqual(
      KNOWN_CLI_TOOLS.filter((tool) => tool !== "none").sort(),
    );
    expect(cliDescriptorFor("none")).toBeUndefined();
    expect(cliDescriptorFor("toString")).toBeUndefined();
  });

  // JSON 里的字符串拿不到字面量类型，这几项的取值范围由测试守住。
  it("供应商类型、平台、包管理器都是前端认识的值", () => {
    const managers = ["brew", "npm", "bun", "curl", "winget", "scoop", undefined];
    for (const [id, descriptor] of Object.entries(CLI_DESCRIPTORS)) {
      for (const type of descriptor.compatibleProviderTypes) {
        expect(PROVIDER_TYPE_META, `${id}: ${type}`).toHaveProperty(type);
      }
      for (const method of descriptor.install.methods) {
        expect(managers, `${id}: ${method.command}`).toContain(method.requires);
        expect(["mac", "linux", "windows"]).toEqual(expect.arrayContaining([...method.platforms]));
      }
    }
  });

  it("推导出的表保持原有内容", () => {
    expect([...YOLO_INHERENT_CLI_TOOLS].sort()).toEqual(["freehand", "jcode", "pi"]);
    expect(AGENT_CATALOG).toHaveLength(12);
    expect(getCliInstallHint("kiro-cli")).toBe(getCliInstallHint("kiro"));
    expect(getCliInstallHint("agy")).toContain("antigravity.google");
  });
});
