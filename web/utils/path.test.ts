import { describe, it, expect } from "vitest";
import { getFileName, stripVerbatimPrefix, getDirName, getProjectName, getWslUncRemotePath, isWslUncPath, toWslPath } from "./path";

describe("getFileName", () => {
  it.each([
    ["正斜杠路径", "/home/user/file.txt", "file.txt"],
    ["反斜杠路径", "C:\\Users\\file.txt", "file.txt"],
    ["仅文件名直接返回", "file.txt", "file.txt"],
    ["空字符串", "", ""],
    ["多级目录路径", "/a/b/c/d/test.rs", "test.rs"],
    ["Windows 多级目录路径", "D:\\workspace\\project\\src\\main.rs", "main.rs"],
    // 实现中 "" || path 返回原始 path
    ["尾部斜杠 - pop 为空字符串时返回原始路径", "/home/user/", "/home/user/"],
  ])("%s", (_label, input, expected) => {
    expect(getFileName(input)).toBe(expected);
  });
});

describe("getDirName", () => {
  it("正斜杠路径提取目录", () => {
    expect(getDirName("/home/user/file.txt")).toBe("/home/user/");
  });

  it("反斜杠路径提取目录（统一为正斜杠）", () => {
    expect(getDirName("C:\\Users\\file.txt")).toBe("C:/Users/");
  });

  it("仅文件名返回空字符串", () => {
    // "file.txt" -> split("/") = ["file.txt"], pop 后 parts = [], 返回 ""
    expect(getDirName("file.txt")).toBe("");
  });

  it("根路径", () => {
    // "/" -> split("/") = ["", ""], pop 后 parts = [""], 返回 "/"
    expect(getDirName("/")).toBe("/");
  });

  it("多级目录", () => {
    expect(getDirName("/a/b/c/file.txt")).toBe("/a/b/c/");
  });

  it("Windows 多级目录", () => {
    expect(getDirName("D:\\workspace\\project\\main.rs")).toBe(
      "D:/workspace/project/"
    );
  });
});

describe("getProjectName", () => {
  it.each([
    ["正斜杠路径提取最后一段", "/home/user/my-project", "my-project"],
    ["反斜杠路径提取最后一段", "C:\\Users\\my-project", "my-project"],
    ["仅名称直接返回", "my-project", "my-project"],
    ["多级目录取最后一段", "/a/b/c/awesome-app", "awesome-app"],
    ["Windows 深层路径", "D:\\workspace\\rust\\cc-panes", "cc-panes"],
    // "".split("/") = [""], pop = "", "" || "" = ""
    ["空字符串返回空字符串", "", ""],
  ])("%s", (_label, input, expected) => {
    expect(getProjectName(input)).toBe(expected);
  });
});

describe("toWslPath", () => {
  it("Windows 驱动器路径转为 WSL 路径", () => {
    expect(toWslPath("D:\\workspace\\cc-book")).toBe("/mnt/d/workspace/cc-book");
  });

  it("WSL localhost UNC 路径转为 Linux 路径", () => {
    expect(toWslPath("\\\\wsl.localhost\\Ubuntu\\home\\dev\\repo")).toBe("/home/dev/repo");
  });

  it("WSL $ UNC 路径转为 Linux 路径", () => {
    expect(toWslPath("\\\\wsl$\\Ubuntu\\home\\dev\\repo")).toBe("/home/dev/repo");
  });

  it("盘符根目录转为 WSL 路径", () => {
    expect(toWslPath("C:\\")).toBe("/mnt/c");
  });

  it("非 Windows 本地路径返回 null", () => {
    expect(toWslPath("/home/user/project")).toBeNull();
  });

  it("空路径返回 null", () => {
    expect(toWslPath("")).toBeNull();
  });
});

describe("getWslUncRemotePath", () => {
  it("提取 WSL UNC 远端路径", () => {
    expect(getWslUncRemotePath("\\\\wsl.localhost\\Ubuntu\\home\\dev\\repo")).toEqual({
      distro: "Ubuntu",
      posix: "/home/dev/repo",
    });
  });

  it("WSL UNC 根目录映射为 /", () => {
    expect(getWslUncRemotePath("\\\\wsl.localhost\\Ubuntu\\")).toEqual({ distro: "Ubuntu", posix: "/" });
  });

  it("非 WSL UNC 路径返回 null", () => {
    expect(getWslUncRemotePath("D:\\workspace\\repo")).toBeNull();
  });
});

describe("isWslUncPath", () => {
  it("识别 wsl.localhost UNC 路径", () => {
    expect(isWslUncPath("\\\\wsl.localhost\\Ubuntu\\home\\dev\\repo")).toBe(true);
  });

  it("识别 wsl$ UNC 路径", () => {
    expect(isWslUncPath("\\\\wsl$\\Ubuntu\\home\\dev\\repo")).toBe(true);
  });

  it("忽略 Windows 本地路径和普通 Linux 路径", () => {
    expect(isWslUncPath("D:\\workspace\\repo")).toBe(false);
    expect(isWslUncPath("/home/dev/repo")).toBe(false);
  });
});

describe("stripVerbatimPrefix", () => {
  // 见 docs/35-unc-path-contamination.md（用 String.raw 避免反斜杠转义噪音）
  it("剥掉 \\?\\ verbatim 前缀", () => {
    expect(
      stripVerbatimPrefix(String.raw`\\?\C:\Users\me\.cc-panes-dev\workspaces\default`),
    ).toBe(String.raw`C:\Users\me\.cc-panes-dev\workspaces\default`);
  });

  it("普通路径原样返回", () => {
    expect(stripVerbatimPrefix(String.raw`C:\Users\me`)).toBe(String.raw`C:\Users\me`);
    expect(stripVerbatimPrefix("/home/dev/repo")).toBe("/home/dev/repo");
    expect(stripVerbatimPrefix(String.raw`\\wsl.localhost\Ubuntu\home`)).toBe(
      String.raw`\\wsl.localhost\Ubuntu\home`,
    );
  });

  it("\\?\\UNC\\ 无法裸剥，保持原样（与后端 dunce 语义一致）", () => {
    expect(stripVerbatimPrefix(String.raw`\\?\UNC\server\share`)).toBe(
      String.raw`\\?\UNC\server\share`,
    );
  });

  it("幂等", () => {
    const once = stripVerbatimPrefix(String.raw`\\?\C:\proj`);
    expect(once).toBe(String.raw`C:\proj`);
    expect(stripVerbatimPrefix(once)).toBe(once);
  });

  it("null / undefined 透传", () => {
    expect(stripVerbatimPrefix(null)).toBeNull();
    expect(stripVerbatimPrefix(undefined)).toBeUndefined();
  });
});
