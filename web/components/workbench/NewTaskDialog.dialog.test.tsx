import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useCallback, useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useWorkspacesStore } from "@/stores";
import type { Workspace } from "@/types";

type DropHandler = (event: { payload: { type: string; paths?: string[]; position: { x: number; y: number } } }) => void;
const hoisted = vi.hoisted(() => ({
  dropHandlers: [] as DropHandler[],
  resolvePaste: vi.fn(),
  attachPaths: vi.fn(),
}));

vi.mock("@/services/runtime", () => ({ isTauriRuntime: () => true }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: (handler: DropHandler) => {
      hoisted.dropHandlers.push(handler);
      return Promise.resolve(() => {
        hoisted.dropHandlers = hoisted.dropHandlers.filter((item) => item !== handler);
      });
    },
  }),
}));
vi.mock("@/components/panes/terminalClipboard", () => ({ resolveTerminalPastePayload: hoisted.resolvePaste }));
vi.mock("@/components/panes/terminalDrop", () => ({ isDropInsideTerminalHost: () => true }));
vi.mock("@/hooks/useCliTools", () => ({ useCliTools: () => ({ installedTools: [{ id: "claude", displayName: "Claude" }] }) }));
// 附件状态换成最小桩：只关心拖放 / 粘贴把哪些路径交给了附件摄取。
vi.mock("@/components/agentchat/useComposerAttachments", () => ({
  useComposerAttachments: () => {
    const [attachments, setAttachments] = useState<Array<{ path: string; name: string }>>([]);
    return {
      attachments,
      // eslint-disable-next-line react-hooks/rules-of-hooks
      clearAttachments: useCallback(() => setAttachments([]), []),
      removeAttachment: (index: number) => setAttachments((list) => list.filter((_, i) => i !== index)),
      attachFromDialog: vi.fn(),
      attachPaths: async (paths: string[]) => {
        hoisted.attachPaths(paths);
        setAttachments((list) => [...list, ...paths.map((path) => ({ path, name: path.split("/").pop() ?? path }))]);
      },
    };
  },
}));
vi.mock("@/components/agentchat/ChatAttachmentList", () => ({
  default: ({ attachments }: { attachments: Array<{ name: string }> }) => (
    <ul data-testid="attachments">{attachments.map((item) => <li key={item.name}>{item.name}</li>)}</ul>
  ),
}));

import { NewTaskDialog } from "./NewTaskDialog";

const ssh = { host: "10.0.0.5", port: 22, user: "dev", remotePath: "/srv/app", machineId: "m-box" };
const workspaces = [
  { id: "w1", name: "mac-ws", path: "/ws/mac", projects: [{ id: "p1", path: "/Users/me/app" }] },
  { id: "w2", name: "box-ws", path: "/ws/box", projects: [{ id: "p2", path: "ssh://dev@10.0.0.5/srv/app", ssh }] },
] as unknown as Workspace[];

function renderDialog() {
  const onSubmit = vi.fn();
  render(<NewTaskDialog open draft={null} onOpenChange={vi.fn()} onSubmit={onSubmit} />);
  return { onSubmit };
}

describe("NewTaskDialog 机器与附件", () => {
  beforeEach(() => {
    hoisted.dropHandlers = [];
    hoisted.resolvePaste.mockReset();
    hoisted.attachPaths.mockReset();
    useWorkspacesStore.setState({ workspaces });
  });

  it("默认本机；选了 SSH 机器只列那台机器的项目，开会话时带上它的 ssh 配置", async () => {
    const user = userEvent.setup();
    const { onSubmit } = renderDialog();
    const machine = screen.getByRole("combobox", { name: "机器" });
    expect(machine).toHaveTextContent("本机");
    expect(screen.getByRole("combobox", { name: "项目" })).toHaveTextContent("app");

    await user.click(machine);
    await user.click(await screen.findByRole("option", { name: "dev@10.0.0.5" }));
    await user.click(screen.getByRole("combobox", { name: "项目" }));
    const options = await screen.findAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual([expect.stringContaining("box-ws")]);
    await user.keyboard("{Escape}");

    fireEvent.change(screen.getByLabelText("标题"), { target: { value: "远端任务" } });
    fireEvent.change(screen.getByLabelText("第一句话（可选）"), { target: { value: "开始" } });
    await user.click(screen.getByRole("button", { name: "创建并开始" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const submit = onSubmit.mock.calls[0][0];
    expect(submit.request.projectPath).toBe("ssh://dev@10.0.0.5/srv/app");
    expect(submit.launch).toEqual(expect.objectContaining({ ssh, workspacePath: "/ws/box" }));
  });

  it("粘贴 Finder 复制的文件：走剪贴板文件清单（不会把文件图标当截图）", async () => {
    hoisted.resolvePaste.mockResolvedValue({ kind: "file", text: "/a/spec.pdf", filePaths: ["/a/spec.pdf"] });
    renderDialog();
    fireEvent.paste(screen.getByLabelText("第一句话（可选）"), {
      clipboardData: { types: ["Files", "text/plain"], items: [{ kind: "file", type: "image/tiff" }], getData: () => "spec.pdf" },
    });
    await waitFor(() => expect(hoisted.attachPaths).toHaveBeenCalledWith(["/a/spec.pdf"]));
    expect(screen.getByLabelText("第一句话（可选）")).toHaveValue("");
  });

  it("文件拖到弹窗任何位置都成附件，同一个文件不重复", async () => {
    renderDialog();
    await waitFor(() => expect(hoisted.dropHandlers.length).toBeGreaterThan(0));
    const drop = (paths: string[]) =>
      act(() => hoisted.dropHandlers.forEach((handler) => handler({ payload: { type: "drop", paths, position: { x: 5, y: 5 } } })));
    drop(["/tmp/shot.png"]);
    await waitFor(() => expect(screen.getByTestId("attachments")).toHaveTextContent("shot.png"));
    drop(["/tmp/shot.png", "/tmp/b.txt"]);
    await waitFor(() => expect(hoisted.attachPaths).toHaveBeenLastCalledWith(["/tmp/b.txt"]));
  });

  it("文字拖进来插到第一句话", () => {
    renderDialog();
    fireEvent.drop(screen.getByTestId("workbench-new-task-dialog"), {
      dataTransfer: { types: ["text/plain"], getData: () => "拖进来的字" },
    });
    expect(screen.getByLabelText("第一句话（可选）")).toHaveValue("拖进来的字");
  });
});
