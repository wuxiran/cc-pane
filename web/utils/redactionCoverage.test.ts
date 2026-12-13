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
    expect(redactionGapReason(off, "notRouted")).toBeNull();
  });

  it("纯 shell 不标", () => {
    for (const cliTool of [null, "none", "shell"]) {
      expect(redactionGapReason({ ...base, cliTool }, "notRouted")).toBeNull();
    }
  });

  it("WSL / SSH 归为 remoteRuntime（优先于 CLI 与账号判断），不依赖后端", () => {
    expect(redactionGapFromMetadata({ ...base, ssh: true })).toBe("remoteRuntime");
    expect(redactionGapFromMetadata({ ...base, wsl: true, cliTool: "gemini" })).toBe("remoteRuntime");
    expect(redactionGapReason({ ...base, ssh: true }, "unknown")).toBe("remoteRuntime");
  });

  it("Claude / Codex 以外的 CLI 归为 unsupportedCli，不依赖后端", () => {
    expect(redactionGapFromMetadata({ ...base, cliTool: "gemini" })).toBe("unsupportedCli");
    expect(redactionGapFromMetadata({ ...base, cliTool: "opencode" })).toBe("unsupportedCli");
    expect(redactionGapReason({ ...base, cliTool: "gemini" }, "pending")).toBe("unsupportedCli");
  });

  it("缺 providerId（可能还在回填）或登录账号：元数据不下结论，交给后端", () => {
    const missing = { ...base, cliTool: "codex", providerId: null, accountKind: null };
    const login = { ...base, accountKind: "login" as const };
    for (const input of [missing, login]) {
      expect(redactionGapFromMetadata(input)).toBeNull();
      expect(isRedactionCandidate(input)).toBe(true);
      expect(redactionGapReason(input, "pending")).toBeNull();
      expect(redactionGapReason(input, "unknown")).toBeNull();
      expect(redactionGapReason(input, "routed")).toBeNull();
      expect(redactionGapReason(input, "notRouted")).toBe("subscriptionLogin");
    }
  });

  it("本机 API key 会话：后端明确答没路由才判 notRouted，答不了不下结论", () => {
    expect(isRedactionCandidate(base)).toBe(true);
    expect(redactionGapReason(base, "pending")).toBeNull();
    expect(redactionGapReason(base, "unknown")).toBeNull();
    expect(redactionGapReason(base, "routed")).toBeNull();
    expect(redactionGapReason(base, "notRouted")).toBe("notRouted");
  });

  it("账号类型未知（供应商未加载）时交给后端判定", () => {
    const unknown = { ...base, accountKind: null };
    expect(isRedactionCandidate(unknown)).toBe(true);
    expect(redactionGapReason(unknown, "notRouted")).toBe("notRouted");
    expect(redactionGapReason(unknown, "unknown")).toBeNull();
  });
});
