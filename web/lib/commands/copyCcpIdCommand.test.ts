// 「复制 CCP ID」命令：复制激活标签 tabId、无激活标签时提示、默认键位 F1。
// 老配置缺键回落 F1 由 Rust 侧 shortcut_defaults.rs 的测试覆盖（merge_missing_defaults）。
import "@/i18n";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePanesStore } from "@/stores";
import { copyTerminalSelection } from "@/components/panes/terminalClipboard";
import { toastOk, toastWarn } from "@/lib/feedback";
import { DEFAULT_SHORTCUT_BINDINGS } from "@/stores/shortcutDefaults";
import { buildBuiltinCommands } from "./builtinCommands";
import { copyCcpId, COPY_CCP_ID_COMMAND_ID } from "./copyCcpIdCommand";

vi.mock("@/components/panes/terminalClipboard", () => ({
  copyTerminalSelection: vi.fn(() => Promise.resolve()),
}));
vi.mock("@/lib/feedback", () => ({
  toastOk: vi.fn(),
  toastWarn: vi.fn(),
  toastErr: vi.fn(),
}));

function setPane(tabs: Array<{ id: string }>, activeTabId: string) {
  usePanesStore.setState({
    rootPane: {
      type: "panel",
      id: "pane-1",
      tabs: tabs.map((tab) => ({
        id: tab.id,
        title: tab.id,
        contentType: "terminal" as const,
        projectId: "proj-1",
        projectPath: "/tmp/p",
        sessionId: null,
      })),
      activeTabId,
    },
    activePaneId: "pane-1",
  });
}

beforeEach(() => {
  vi.clearAllMocks();
});

describe("copy-ccp-id 命令", () => {
  it("注册为内置命令，进入命令面板（不隐藏）", () => {
    const cmd = buildBuiltinCommands().find((item) => item.id === COPY_CCP_ID_COMMAND_ID);
    expect(cmd).toBeDefined();
    expect(cmd?.hiddenFromPalette).toBeFalsy();
  });

  it("复制激活面板的激活标签的裸 tabId 并给出成功提示", async () => {
    setPane([{ id: "tab-aaa" }, { id: "tab-bbb" }], "tab-bbb");
    const cmd = buildBuiltinCommands().find((item) => item.id === COPY_CCP_ID_COMMAND_ID)!;
    await cmd.run({});
    expect(copyTerminalSelection).toHaveBeenCalledTimes(1);
    expect(copyTerminalSelection).toHaveBeenCalledWith("tab-bbb");
    expect(toastOk).toHaveBeenCalledWith(expect.stringContaining("tab-bbb"));
    expect(toastWarn).not.toHaveBeenCalled();
  });

  it("右键菜单显式指定的标签优先于激活标签", async () => {
    setPane([{ id: "tab-aaa" }, { id: "tab-bbb" }], "tab-bbb");
    await expect(copyCcpId({ paneId: "pane-1", tabId: "tab-aaa" })).resolves.toBe("tab-aaa");
    expect(copyTerminalSelection).toHaveBeenCalledWith("tab-aaa");
  });

  it("没有激活标签时不写剪贴板，并提示没有可复制的内容", async () => {
    setPane([], "");
    await expect(copyCcpId()).resolves.toBeNull();
    expect(copyTerminalSelection).not.toHaveBeenCalled();
    expect(toastOk).not.toHaveBeenCalled();
    expect(toastWarn).toHaveBeenCalledTimes(1);
  });
});

describe("copy-ccp-id 默认键位", () => {
  it("默认键位是 F1，且 F1 未被其他默认动作占用", () => {
    expect(DEFAULT_SHORTCUT_BINDINGS[COPY_CCP_ID_COMMAND_ID]).toBe("F1");
    const owners = Object.entries(DEFAULT_SHORTCUT_BINDINGS).filter(([, combo]) => combo === "F1");
    expect(owners.map(([id]) => id)).toEqual([COPY_CCP_ID_COMMAND_ID]);
  });
});
