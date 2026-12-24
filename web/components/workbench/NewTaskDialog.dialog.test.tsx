import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useCallback, useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useLaunchProfilesStore, useProvidersStore, useSshMachinesStore, useWorkspacesStore } from "@/stores";
import type { Workspace } from "@/types";
import type { TaskThread } from "@/types/workbench";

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
vi.mock("@/hooks/useCliTools", () => ({ useCliTools: () => ({ installedTools: [{ id: "claude", displayName: "Claude" }], tools: [] }) }));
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

import { NewTaskDialog, type NewTaskDraft } from "./NewTaskDialog";

const ssh = { host: "10.0.0.5", port: 22, user: "dev", remotePath: "/srv/app", machineId: "m-box" };
const workspaces = [
  { id: "w1", name: "mac-ws", path: "/ws/mac", projects: [{ id: "p1", path: "/Users/me/app" }] },
  { id: "w2", name: "box-ws", path: "/ws/box", projects: [{ id: "p2", path: "ssh://dev@10.0.0.5/srv/app", ssh }] },
] as unknown as Workspace[];

function renderDialog(draft: NewTaskDraft | null = null) {
  const onSubmit = vi.fn();
  render(<NewTaskDialog open draft={draft} onOpenChange={vi.fn()} onSubmit={onSubmit} />);
  return { onSubmit };
}

describe("NewTaskDialog 机器与附件", () => {
  beforeEach(() => {
    hoisted.dropHandlers = [];
    hoisted.resolvePaste.mockReset();
    hoisted.attachPaths.mockReset();
    useWorkspacesStore.setState({ workspaces, expandedWorkspaceId: null });
    useSshMachinesStore.setState({ machines: [] });
    useProvidersStore.setState({ providers: [{ id: "prov-a", name: "公司 API", providerType: "anthropic", accounts: [] }] } as never);
    useLaunchProfilesStore.setState({ profiles: [{ id: "lp-1", name: "严格模式", targetTools: [] }] } as never);
  });

  it("只建卡时禁用启动环境，未选完的供应商不阻止建卡", async () => {
    const { onSubmit } = renderDialog();
    const mode = screen.getByLabelText("Provider 模式");
    expect(mode).toBeDisabled();
    const prompt = screen.getByLabelText("第一句话（可选）");
    fireEvent.change(prompt, { target: { value: "开始" } });
    expect(mode).toBeEnabled();
    fireEvent.change(mode, { target: { value: "explicit" } });
    fireEvent.change(prompt, { target: { value: "" } });
    fireEvent.change(screen.getByLabelText("标题"), { target: { value: "稍后开始" } });
    await userEvent.setup().click(screen.getByRole("button", { name: "创建" }));
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0][0].launch.providerSelection).not.toBe("explicit");
  });

  it("启动环境：默认跟随绑定，不改工作空间解析出的供应商", async () => {
    const user = userEvent.setup();
    const { onSubmit } = renderDialog();
    expect(screen.getByLabelText("Provider 模式")).toHaveValue("inherit");
    fireEvent.change(screen.getByLabelText("标题"), { target: { value: "t" } });
    fireEvent.change(screen.getByLabelText("第一句话（可选）"), { target: { value: "开始" } });
    await user.click(screen.getByRole("button", { name: "创建并开始" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const launch = onSubmit.mock.calls[0][0].launch;
    expect(launch.providerSelection).toBe("inherit");
    expect(launch.launchProfileId).toBeUndefined();
  });

  it("启动环境：指定供应商和启动档后带进启动参数；没选具体供应商不能创建", async () => {
    const user = userEvent.setup();
    const { onSubmit } = renderDialog();
    fireEvent.change(screen.getByLabelText("标题"), { target: { value: "t" } });
    fireEvent.change(screen.getByLabelText("第一句话（可选）"), { target: { value: "开始" } });
    fireEvent.change(screen.getByLabelText("Provider 模式"), { target: { value: "explicit" } });
    expect(screen.getByRole("button", { name: "创建并开始" })).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Provider"), { target: { value: "prov-a" } });
    fireEvent.change(screen.getByLabelText("启动配置"), { target: { value: "lp-1" } });
    await user.click(screen.getByRole("button", { name: "创建并开始" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    expect(onSubmit.mock.calls[0][0].launch).toEqual(expect.objectContaining({
      providerSelection: "explicit",
      providerId: "prov-a",
      launchProfileId: "lp-1",
      path: "/ws/mac",
    }));
  });

  it("选的是工作空间：本机启动在工作空间根目录，任务按工作空间归组", async () => {
    const user = userEvent.setup();
    const { onSubmit } = renderDialog();
    expect(screen.getByRole("combobox", { name: "机器" })).toHaveTextContent("本机");
    const workspace = screen.getByRole("combobox", { name: "工作空间" });
    expect(workspace).toHaveTextContent("mac-ws");
    await user.click(workspace);
    const options = await screen.findAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual([
      expect.stringContaining("mac-ws"),
      expect.stringContaining("box-ws"),
    ]);
    expect(options[0]).toHaveTextContent("1 个项目");
    await user.keyboard("{Escape}");

    fireEvent.change(screen.getByLabelText("标题"), { target: { value: "本机任务" } });
    fireEvent.change(screen.getByLabelText("第一句话（可选）"), { target: { value: "开始" } });
    await user.click(screen.getByRole("button", { name: "创建并开始" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const submit = onSubmit.mock.calls[0][0];
    expect(submit.request).toEqual(expect.objectContaining({ projectPath: "/ws/mac", workspaceName: "mac-ws", pendingCli: "claude" }));
    expect(submit.launch).toEqual(expect.objectContaining({ path: "/ws/mac", workspacePath: "/ws/mac", workspaceName: "mac-ws", cliTool: "claude" }));
    expect(submit.launch.ssh).toBeUndefined();
  });

  it("选了 SSH 机器只列能去那台机器的工作空间，开会话时带上它的 ssh 配置", async () => {
    const user = userEvent.setup();
    const { onSubmit } = renderDialog();
    await user.click(screen.getByRole("combobox", { name: "机器" }));
    await user.click(await screen.findByRole("option", { name: "dev@10.0.0.5" }));
    await user.click(screen.getByRole("combobox", { name: "工作空间" }));
    const options = await screen.findAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual([expect.stringContaining("box-ws")]);
    await user.keyboard("{Escape}");

    fireEvent.change(screen.getByLabelText("标题"), { target: { value: "远端任务" } });
    fireEvent.change(screen.getByLabelText("第一句话（可选）"), { target: { value: "开始" } });
    await user.click(screen.getByRole("button", { name: "创建并开始" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const submit = onSubmit.mock.calls[0][0];
    expect(submit.request.projectPath).toBe("ssh://dev@10.0.0.5/srv/app");
    expect(submit.request.workspaceName).toBe("box-ws");
    expect(submit.launch).toEqual(expect.objectContaining({ ssh, workspacePath: "/ws/box" }));
  });

  it("新建子任务默认选父卡的工作空间和它跑的机器", () => {
    const parent = { id: "t1", title: "父任务", project: { path: "ssh://dev@10.0.0.5/srv/app", workspace: "box-ws" } } as TaskThread;
    renderDialog({ parent });
    expect(screen.getByRole("combobox", { name: "机器" })).toHaveTextContent("dev@10.0.0.5");
    expect(screen.getByRole("combobox", { name: "工作空间" })).toHaveTextContent("box-ws");
  });

  it("在此工作空间新建任务：选那张卡的工作空间和机器，不挂父任务", async () => {
    const user = userEvent.setup();
    useWorkspacesStore.setState({ workspaces, expandedWorkspaceId: "w1" });
    const { onSubmit } = renderDialog({ projectPath: "ssh://dev@10.0.0.5/srv/app", workspaceName: "box-ws" });
    expect(screen.getByRole("heading", { name: "新建任务" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "机器" })).toHaveTextContent("dev@10.0.0.5");
    expect(screen.getByRole("combobox", { name: "工作空间" })).toHaveTextContent("box-ws");
    fireEvent.change(screen.getByLabelText("标题"), { target: { value: "平行任务" } });
    await user.click(screen.getByRole("button", { name: "创建" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalled());
    const { request } = onSubmit.mock.calls[0][0];
    expect(request).toEqual(expect.objectContaining({ workspaceName: "box-ws", projectPath: "ssh://dev@10.0.0.5/srv/app" }));
    expect(request.parent).toBeUndefined();
  });

  it("工作空间名优先于路径反查", () => {
    useWorkspacesStore.setState({ workspaces, expandedWorkspaceId: null });
    renderDialog({ projectPath: "/elsewhere", workspaceName: "box-ws" });
    expect(screen.getByRole("combobox", { name: "工作空间" })).toHaveTextContent("box-ws");
  });

  it("没有提示时默认侧栏当前展开的工作空间；只有一台机器时不显示机器选择", () => {
    useWorkspacesStore.setState({
      workspaces: [workspaces[0], { ...workspaces[0], id: "w3", name: "other-ws", path: "/ws/other" }],
      expandedWorkspaceId: "w3",
    });
    renderDialog();
    expect(screen.queryByRole("combobox", { name: "机器" })).toBeNull();
    expect(screen.getByRole("combobox", { name: "工作空间" })).toHaveTextContent("other-ws");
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
