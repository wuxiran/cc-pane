import { describe, expect, it } from "vitest";
import { SENSITIVE_MASK, looksLikeUrl, maskSensitive } from "./sensitiveText";

describe("maskSensitive", () => {
  it("整段遮掉账号名和邮箱，不泄露长度", () => {
    expect(maskSensitive("alice@example.com")).toBe(SENSITIVE_MASK);
    expect(maskSensitive("工作号")).toBe(SENSITIVE_MASK);
    expect(maskSensitive("a")).toBe(SENSITIVE_MASK);
  });

  it("空值不冒出占位", () => {
    expect(maskSensitive("")).toBe("");
    expect(maskSensitive(null)).toBe("");
    expect(maskSensitive(undefined, "url")).toBe("");
  });

  it("下拉选项带序号区分", () => {
    expect(maskSensitive("工作号", "text", 2)).toBe(`${SENSITIVE_MASK} 2`);
  });

  it("URL 只遮域名和端口，保留协议与路径", () => {
    expect(maskSensitive("https://relay.example.com/v1", "url")).toBe(`https://${SENSITIVE_MASK}/v1`);
    expect(maskSensitive("http://user:pw@10.0.0.1:8080/api?x=1", "url")).toBe(`http://${SENSITIVE_MASK}/api?x=1`);
    expect(maskSensitive("https://relay.example.com", "url")).toBe(`https://${SENSITIVE_MASK}`);
    expect(maskSensitive("relay.example.com", "url")).toBe(SENSITIVE_MASK);
  });

  it("Magpie 成员只遮账号部分", () => {
    expect(maskSensitive("codex-work/gpt-5", "member")).toBe(`${SENSITIVE_MASK}/gpt-5`);
    expect(maskSensitive("claude-opus", "member")).toBe("claude-opus");
  });
});

describe("looksLikeUrl", () => {
  it("只认带协议和主机的值", () => {
    expect(looksLikeUrl("https://api.example.com")).toBe(true);
    expect(looksLikeUrl("600000")).toBe(false);
    expect(looksLikeUrl("https://")).toBe(false);
  });
});
