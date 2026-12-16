import { describe, expect, it } from "vitest";
import { promptWithAttachments } from "./NewTaskDialog";

describe("promptWithAttachments", () => {
  it("附件路径跟在第一句话后面；只有附件也算填了第一句话", () => {
    expect(promptWithAttachments(" 看这张图 ", ["/tmp/a b.png"], "local")).toBe("看这张图\n'/tmp/a b.png'");
    expect(promptWithAttachments("", ["/tmp/a.txt"], "local")).toBe("'/tmp/a.txt'");
    expect(promptWithAttachments("  ", [], "local")).toBeNull();
  });

  it("WSL 项目转成 guest 路径，SSH 项目不发本机路径", () => {
    expect(promptWithAttachments("x", ["D:\\a\\b.png"], "wsl")).toBe("x\n'/mnt/d/a/b.png'");
    expect(promptWithAttachments("x", ["/tmp/a.png"], "ssh")).toBe("x");
  });
});
