import { describe, expect, it } from "vitest";
import {
  isRedactionCandidate,
  redactionGapFromMetadata,
  redactionGapReason,
  type RedactionCoverageInput,
} from "./redactionCoverage";

const base: RedactionCoverageInput = {
  featureOn: true,
  cliTool: "claude",
  ssh: false,
  wsl: false,
  providerId: "relay",
  accountKind: "api_key",
};

describe("redactionCoverage", () => {
  it("开关关着时不下任何结论", () => {
    const off = { ...base, featureOn: false, ssh: true };
    expect(redactionGapFromMetadata(off)).toBeNull();
    expect(isRedactionCandidate(off)).toBe(false);
    expect(redactionGapReason(off, { statsLoaded: true, routed: false })).toBeNull();
  });

  it("纯 shell 不标", () => {
    for (const cliTool of [null, "none", "shell"]) {
      expect(redactionGapReason({ ...base, cliTool }, { statsLoaded: true, routed: false })).toBeNull();
    }
  });

  it("WSL / SSH 归为 remoteRuntime（优先于 CLI 与账号判断）", () => {
    expect(redactionGapFromMetadata({ ...base, ssh: true })).toBe("remoteRuntime");
    expect(redactionGapFromMetadata({ ...base, wsl: true, cliTool: "gemini" })).toBe("remoteRuntime");
  });

  it("Claude / Codex 以外的 CLI 归为 unsupportedCli", () => {
    expect(redactionGapFromMetadata({ ...base, cliTool: "gemini" })).toBe("unsupportedCli");
    expect(redactionGapFromMetadata({ ...base, cliTool: "opencode" })).toBe("unsupportedCli");
  });

  it("订阅登录或原生启动归为 subscriptionLogin", () => {
    expect(redactionGapFromMetadata({ ...base, accountKind: "login" })).toBe("subscriptionLogin");
    expect(redactionGapFromMetadata({ ...base, cliTool: "codex", providerId: null, accountKind: null })).toBe("subscriptionLogin");
  });

  it("本机 API key 会话：后端确认没有路由才判 notRouted", () => {
    expect(isRedactionCandidate(base)).toBe(true);
    expect(redactionGapReason(base, { statsLoaded: false, routed: false })).toBeNull();
    expect(redactionGapReason(base, { statsLoaded: true, routed: true })).toBeNull();
    expect(redactionGapReason(base, { statsLoaded: true, routed: false })).toBe("notRouted");
  });

  it("账号类型未知（供应商未加载）时交给后端判定", () => {
    const unknown = { ...base, accountKind: null };
    expect(isRedactionCandidate(unknown)).toBe(true);
    expect(redactionGapReason(unknown, { statsLoaded: true, routed: false })).toBe("notRouted");
  });
});
