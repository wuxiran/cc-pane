import { describe, expect, it } from "vitest";
import { FALLBACK_INJECTION_PROFILES } from "@/services/cliInjectionProfileService";
import { cliReceivesMcp, mcpReachByRuntime } from "./mcpReach";

const profile = (id: string) => FALLBACK_INJECTION_PROFILES[id];

describe("mcpReach（docs/110 批 5）", () => {
  it("远程 MCP 按传输方式与请求头过滤，规则与 remoteMcpSupported 一致", () => {
    const sse = { kind: "shared" as const, remote: { transport: "sse", hasHeaders: false } };
    expect(cliReceivesMcp(profile("claude"), sse, "local")).toBe(true);
    expect(cliReceivesMcp(profile("codex"), sse, "local")).toBe(false);
    const withHeaders = { kind: "shared" as const, remote: { transport: "http", hasHeaders: true } };
    expect(cliReceivesMcp(profile("claude"), withHeaders, "local")).toBe(true);
    expect(cliReceivesMcp(profile("claude"), withHeaders, "wsl")).toBe(true);
    expect(cliReceivesMcp(profile("claude"), sse, "wsl")).toBe(true);
    expect(cliReceivesMcp(profile("codex"), withHeaders, "wsl")).toBe(false);
    expect(cliReceivesMcp(profile("claude"), withHeaders, "ssh")).toBe(false);
  });

  it("SSH 一个都收不到；WSL 只有描述里 WSL MCP 不为 none 的 CLI", () => {
    const reach = mcpReachByRuntime(FALLBACK_INJECTION_PROFILES, { kind: "shared", remote: null });
    expect(reach.ssh).toEqual([]);
    expect(reach.wsl).toEqual(expect.arrayContaining(["claude", "codex", "opencode"]));
    expect(reach.wsl).not.toContain("cursor");
    // 本机：声明了共享 MCP 的 CLI 全能收到；kiro / fx / muse 等裸启动终端 CLI 不注入 MCP
    const sharedClis = Object.entries(FALLBACK_INJECTION_PROFILES)
      .filter(([, item]) => item.mcp.shared)
      .map(([id]) => id)
      .sort();
    expect(sharedClis).not.toContain("kiro");
    expect(reach.local).toEqual(sharedClis);
  });

  it("工作空间层的 stdio 条目在 WSL 里只有 Claude 收得到（回宿主侧运行）", () => {
    const stdio = { kind: "layer" as const, http: false };
    expect(mcpReachByRuntime(FALLBACK_INJECTION_PROFILES, stdio).wsl).toEqual(["claude"]);
    expect(mcpReachByRuntime(FALLBACK_INJECTION_PROFILES, stdio).ssh).toEqual([]);
    for (const cli of ["claude", "codex", "opencode"]) {
      expect(cliReceivesMcp(profile(cli), { kind: "layer", http: true }, "wsl")).toBe(true);
    }
    expect(cliReceivesMcp(null, { kind: "ccpanes" }, "local")).toBe(false);
  });
});
