import { describe, expect, it } from "vitest";
import { isWebSocketDesyncMessage, parseWebSocketOutput, webSocketControlType } from "./terminalServiceShared";

describe("webSocketControlType", () => {
  it("识别 desync 与 claim-lost 控制帧", () => {
    expect(webSocketControlType('{"type":"desync"}')).toBe("desync");
    expect(webSocketControlType('{"type":"claim-lost"}')).toBe("claim-lost");
    expect(isWebSocketDesyncMessage('{"type":"desync"}')).toBe(true);
    expect(isWebSocketDesyncMessage('{"type":"claim-lost"}')).toBe(false);
  });

  it("输出帧与非 JSON 文本不是控制帧（即使正文里出现关键字）", () => {
    expect(webSocketControlType('{"type":"output","data":"claim-lost desync"}')).toBeNull();
    expect(webSocketControlType("plain desync text")).toBeNull();
    expect(webSocketControlType(new ArrayBuffer(4))).toBeNull();
  });

  it("claim-lost 不会被当成终端输出注入 xterm", () => {
    expect(parseWebSocketOutput('{"type":"claim-lost"}')).toEqual({ data: "" });
  });
});
