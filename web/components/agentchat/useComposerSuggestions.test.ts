import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { useComposerSuggestions } from "./useComposerSuggestions";

const fsMock = vi.hoisted(() => ({ searchProjectFiles: vi.fn() }));
const skillMock = vi.hoisted(() => ({ listProjectSkills: vi.fn(), listUserSkills: vi.fn() }));
vi.mock("@/services/filesystemService", () => ({ filesystemService: fsMock }));
vi.mock("@/services/skillService", () => ({ skillService: skillMock }));

const commands = [{ name: "review", description: "Review code" }, { name: "deploy-check" }];

function run(draft: string, availableCommands = commands) {
  return renderHook(() => useComposerSuggestions({ draft, cwd: "/repo", availableCommands }));
}

describe("useComposerSuggestions", () => {
  beforeEach(() => {
    fsMock.searchProjectFiles.mockReset();
    skillMock.listProjectSkills.mockReset();
    skillMock.listUserSkills.mockReset();
  });

  it("`/` 开头按前缀列出 agent 命令", () => {
    const { result } = run("/re");
    expect(result.current.items.map((item) => item.nextDraft)).toEqual(["/review "]);
  });

  it("`@` 搜索项目文件，选中后替换末尾的 @query 并保留前文", async () => {
    fsMock.searchProjectFiles.mockResolvedValue({ paths: ["web/app/main.tsx"], truncated: false });
    const { result } = run("看看 @mai");
    await waitFor(() => expect(result.current.items).toHaveLength(1));
    expect(fsMock.searchProjectFiles).toHaveBeenCalledWith("/repo", "mai", 8);
    expect(result.current.items[0]).toMatchObject({
      kind: "file",
      label: "main.tsx",
      nextDraft: "看看 @web/app/main.tsx ",
    });
  });

  it("`@` 搜索失败（如远端会话）时没有候选，只留提示", async () => {
    fsMock.searchProjectFiles.mockRejectedValue(new Error("not found"));
    const { result } = run("@x");
    await waitFor(() => expect(fsMock.searchProjectFiles).toHaveBeenCalled());
    expect(result.current.items).toEqual([]);
    expect(result.current.mentionPending).toBe("x");
  });

  it("`$` 合并项目与用户技能（同名去重），agent 有同名命令且位于开头时改用 /name", async () => {
    skillMock.listProjectSkills.mockResolvedValue([{ name: "review", description: "项目版" }]);
    skillMock.listUserSkills.mockResolvedValue([
      { name: "review", description: "用户版" },
      { name: "gen-image", description: "生成图片" },
    ]);
    const atStart = run("$");
    await waitFor(() => expect(atStart.result.current.items).toHaveLength(3));
    expect(atStart.result.current.items.map((item) => [item.label, item.detail, item.nextDraft])).toEqual([
      ["$gen-image", "生成图片", "$gen-image "],
      ["$review", "项目版", "/review "],
      // agent 广告、本地没有的命令补在后面
      ["$deploy-check", undefined, "/deploy-check "],
    ]);

    const midSentence = run("先 $rev");
    await waitFor(() => expect(midSentence.result.current.items).toHaveLength(1));
    expect(midSentence.result.current.items[0].nextDraft).toBe("先 $review ");
  });

  it("`$` 本地扫不到技能时（Claude 的插件 / 用户技能），仍列出 agent 广告的命令", async () => {
    skillMock.listProjectSkills.mockResolvedValue([]);
    skillMock.listUserSkills.mockResolvedValue([]);
    const claudeCommands = [
      { name: "ccbook:check-backend", description: "检查后端规范" },
      { name: "simplify", description: "Simplify code" },
    ];
    const { result } = run("$check", claudeCommands);
    await waitFor(() => expect(skillMock.listUserSkills).toHaveBeenCalled());
    expect(result.current.items.map((item) => [item.kind, item.label, item.nextDraft])).toEqual([
      ["skill", "$ccbook:check-backend", "/ccbook:check-backend "],
    ]);
    expect(result.current.skillPending).toBeNull();
  });

  it("`$` 本地技能对上插件命名空间命令时用 `/plugin:name`", async () => {
    skillMock.listProjectSkills.mockResolvedValue([]);
    skillMock.listUserSkills.mockResolvedValue([{ name: "check-backend", description: "本地" }]);
    const { result } = run("$check", [{ name: "ccbook:check-backend", description: "插件" }]);
    await waitFor(() => expect(result.current.items[0]?.detail).toBe("本地"));
    expect(result.current.items.map((item) => item.nextDraft)).toEqual(["/ccbook:check-backend "]);
  });

  it("`$` 没有候选时给出加载中 / 无匹配提示，而不是毫无反应", async () => {
    let resolveUser: (value: never[]) => void = () => {};
    skillMock.listProjectSkills.mockResolvedValue([]);
    skillMock.listUserSkills.mockReturnValue(new Promise((resolve) => { resolveUser = resolve; }));
    const { result } = run("$zz", []);
    expect(result.current.skillPending).toEqual({ query: "zz", loading: true });
    resolveUser([]);
    await waitFor(() => expect(result.current.skillPending).toEqual({ query: "zz", loading: false }));
  });

  it("普通文本不出菜单", () => {
    const { result } = run("hello world");
    expect(result.current.items).toEqual([]);
    expect(fsMock.searchProjectFiles).not.toHaveBeenCalled();
  });
});
