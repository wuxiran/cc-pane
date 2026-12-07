// 输入区附件三入口：粘贴（后端 CF_HDROP 文件清单 / 截图落盘兜底）与 Tauri
// 原生拖放。网页层剪贴板/拖放在 WebView2 下拿不到文件，组件依赖后端命令，
// 这里全部按 Tauri 运行时 mock。
import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { readText } from "@tauri-apps/plugin-clipboard-manager";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { screenshotService } from "@/services/screenshotService";
import { handleErrorSilent } from "@/utils/errorHandler";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import { TooltipProvider } from "@/components/ui/tooltip";
import ChatComposer from "./ChatComposer";

vi.mock("@/services/runtime", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  isTauriRuntime: () => true,
}));
vi.mock("@/services/screenshotService", () => ({
  screenshotService: { saveClipboardImage: vi.fn(), saveImageAttachment: vi.fn(), trigger: vi.fn().mockResolvedValue(undefined) },
}));

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  readText: vi.fn().mockResolvedValue(""),
  writeText: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@/utils/assetUrl", () => ({ toAssetUrl: (path: string) => `asset://local/${encodeURIComponent(path)}` }));

vi.mock("@/utils/errorHandler", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  handleErrorSilent: vi.fn(),
}));

type DropPayload =
  | { type: "enter"; paths: string[]; position: { x: number; y: number } }
  | { type: "over"; position: { x: number; y: number } }
  | { type: "drop"; paths: string[]; position: { x: number; y: number } }
  | { type: "leave" };
let dropHandler: ((event: { payload: DropPayload }) => void) | null = null;
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: (handler: (event: { payload: DropPayload }) => void) => {
      dropHandler = handler;
      return Promise.resolve(() => {});
    },
  }),
}));

const CHAT = "tab-composer-test";

function mockInvoke(clipboardPaths: string[]) {
  vi.mocked(invoke).mockImplementation(((command: string) => {
    if (command === "read_clipboard_file_paths") return Promise.resolve(clipboardPaths);
    return Promise.resolve(null);
  }) as typeof invoke);
}

function renderComposer({ inDropZone = false } = {}) {
  const composer = (
    <ChatComposer
      chatId={CHAT}
      cwd="C:\\proj"
      phase="ready"
      generating={false}
      availableCommands={[]}
    />
  );
  return render(
    <TooltipProvider>
      {inDropZone ? (
        <section data-testid="drop-zone" data-agent-chat-drop-zone="">
          <div data-testid="message-list">messages</div>
          {composer}
        </section>
      ) : composer}
    </TooltipProvider>,
  );
}

function pasteData(overrides: { text?: string; imageFiles?: File[] } = {}) {
  const files = overrides.imageFiles ?? [];
  return {
    clipboardData: {
      items: files.map((file) => ({ kind: "file", type: file.type, getAsFile: () => file })),
      files,
      getData: (type: string) => (type === "text/plain" ? overrides.text ?? "" : ""),
    },
  };
}

beforeEach(() => {
  dropHandler = null;
  vi.clearAllMocks();
  Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
  useAgentChatStore.getState().dropChat(CHAT);
  useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "claude", phase: "ready" });
  document.elementFromPoint = (() => null) as unknown as typeof document.elementFromPoint;
});

describe("ChatComposer 附件与粘贴", () => {
  it("粘贴资源管理器复制的文件：后端文件清单 → resource_link 附件 chip", async () => {
    mockInvoke(["C:\\repo\\notes.md"]);
    renderComposer();
    await act(async () => {
      fireEvent.paste(screen.getByRole("textbox"), pasteData());
    });
    expect(await screen.findByText("notes.md")).toBeInTheDocument();
  });

  it("粘贴纯文本：剪贴板没有文件时照常插到光标处", async () => {
    mockInvoke([]);
    renderComposer();
    const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.paste(textarea, pasteData({ text: "hello" }));
    });
    expect(textarea.value).toContain("hello");
  });

  it("macOS 的 Ctrl+V：不等网页 paste，直接读系统剪贴板位图挂成附件", async () => {
    mockInvoke([]);
    vi.mocked(screenshotService.saveClipboardImage).mockResolvedValue({ filePath: "/shots/ctrl-v.png", width: 2, height: 1 });
    renderComposer();
    await act(async () => {
      fireEvent.keyDown(screen.getByRole("textbox"), { key: "v", ctrlKey: true });
    });
    expect(screenshotService.saveClipboardImage).toHaveBeenCalledTimes(1);
    expect(await screen.findByText("ctrl-v.png")).toBeInTheDocument();
  });

  it("macOS 的 Ctrl+V：剪贴板没有文件和图时退回插入文字", async () => {
    mockInvoke([]);
    vi.mocked(screenshotService.saveClipboardImage).mockResolvedValue(null);
    vi.mocked(readText).mockResolvedValueOnce("from-clipboard");
    renderComposer();
    const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.keyDown(textarea, { key: "v", ctrlKey: true });
    });
    await waitFor(() => expect(textarea.value).toContain("from-clipboard"));
  });

  it("非 macOS 的 Ctrl+V 交给系统粘贴，不拦截", async () => {
    Object.defineProperty(navigator, "platform", { configurable: true, value: "Win32" });
    mockInvoke([]);
    renderComposer();
    await act(async () => {
      fireEvent.keyDown(screen.getByRole("textbox"), { key: "v", ctrlKey: true });
    });
    expect(screenshotService.saveClipboardImage).not.toHaveBeenCalled();
  });

  it("⌘V 网页剪贴板里什么都没有：问后端读一次系统位图", async () => {
    mockInvoke([]);
    vi.mocked(screenshotService.saveClipboardImage).mockResolvedValue({ filePath: "/shots/cmd-v.png", width: 2, height: 1 });
    renderComposer();
    await act(async () => {
      fireEvent.paste(screen.getByRole("textbox"), pasteData());
    });
    expect(await screen.findByText("cmd-v.png")).toBeInTheDocument();
  });

  it("引擎不支持内嵌图：粘贴图片落盘转文件引用，不再丢弃", async () => {
    mockInvoke([]);
    vi.mocked(screenshotService.saveImageAttachment).mockResolvedValue({
      filePath: "C:\\shots\\paste-1.png",
      width: 2,
      height: 1,
    });
    renderComposer();
    const file = new File(["img"], "pasted.png", { type: "image/png" });
    await act(async () => {
      fireEvent.paste(screen.getByRole("textbox"), pasteData({ imageFiles: [file] }));
    });
    expect(await screen.findByText("paste-1.png")).toBeInTheDocument();
    expect(screenshotService.saveImageAttachment).toHaveBeenCalledWith("aW1n");
    expect(screenshotService.saveClipboardImage).not.toHaveBeenCalled();
  });

  it("Tauri 原生拖放：drop 落在输入区内时路径转附件", async () => {
    mockInvoke([]);
    renderComposer();
    const textarea = screen.getByRole("textbox");
    document.elementFromPoint = (() =>
      textarea) as unknown as typeof document.elementFromPoint;
    await vi.waitFor(() => expect(dropHandler).not.toBeNull());
    act(() => {
      dropHandler?.({
        payload: { type: "drop", paths: ["C:\\dir\\report.pdf"], position: { x: 4, y: 8 } },
      });
    });
    expect(await screen.findByText("report.pdf")).toBeInTheDocument();
  });

  it("Tauri 原生拖放：整个对话区都是落点，悬停时对话区显示提示层", async () => {
    mockInvoke([]);
    renderComposer({ inDropZone: true });
    const zone = screen.getByTestId("drop-zone");
    let target: Element = screen.getByTestId("message-list");
    document.elementFromPoint = (() => target) as unknown as typeof document.elementFromPoint;
    await vi.waitFor(() => expect(dropHandler).not.toBeNull());

    act(() => dropHandler?.({ payload: { type: "over", position: { x: 4, y: 8 } } }));
    expect(zone).toHaveAttribute("data-chat-drop-active", "true");
    expect(zone.dataset.chatDropLabel).toMatch(/松开添加到对话|Drop to add/);

    target = document.body;
    act(() => dropHandler?.({ payload: { type: "over", position: { x: 4, y: 8 } } }));
    expect(zone).not.toHaveAttribute("data-chat-drop-active");

    target = screen.getByTestId("message-list");
    act(() => dropHandler?.({
      payload: { type: "drop", paths: ["C:\\dir\\notes.md"], position: { x: 4, y: 8 } },
    }));
    expect(zone).not.toHaveAttribute("data-chat-drop-active");
    expect(await screen.findByText("notes.md")).toBeInTheDocument();
  });

  it("HTML5 image drop persists the dropped bytes instead of reading unrelated clipboard contents", async () => {
    mockInvoke([]);
    vi.mocked(screenshotService.saveImageAttachment).mockResolvedValue({ filePath: "/tmp/dropped.png", width: 2, height: 1 });
    const { container } = renderComposer();
    const file = new File(["drop"], "actual.png", { type: "image/png" });
    fireEvent.drop(container.querySelector(".agent-chat-composer-shell")!, { dataTransfer: { files: [file] } });
    expect(await screen.findByText("dropped.png")).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "dropped.png" })).toBeInTheDocument();
    expect(screenshotService.saveImageAttachment).toHaveBeenCalledWith("ZHJvcA==");
    expect(screenshotService.saveClipboardImage).not.toHaveBeenCalled();
  });

  it("rejects oversized image files before allocating a FileReader/base64 payload", () => {
    renderComposer();
    const file = new File(["small"], "large.png", { type: "image/png" });
    Object.defineProperty(file, "size", { value: 10 * 1024 * 1024 + 1 });
    const read = vi.spyOn(FileReader.prototype, "readAsDataURL");
    fireEvent.paste(screen.getByRole("textbox"), pasteData({ imageFiles: [file] }));
    expect(read).not.toHaveBeenCalled();
    expect(screenshotService.saveImageAttachment).not.toHaveBeenCalled();
    expect(useAgentChatStore.getState().chats[CHAT].items).toEqual(expect.arrayContaining([expect.objectContaining({ type: "notice" })]));
    read.mockRestore();
  });

  it("keeps an inline pasted image as an unsent preview and removes it without sending", async () => {
    useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "claude", phase: "ready", agentCapabilities: { promptCapabilities: { image: true } } });
    renderComposer();
    fireEvent.paste(screen.getByRole("textbox"), pasteData({ imageFiles: [new File(["image"], "pasted.png", { type: "image/png" })] }));
    expect(await screen.findByRole("img", { name: "pasted.png" })).toHaveAttribute("src", "data:image/png;base64,aW1hZ2U=");
    expect(screenshotService.saveImageAttachment).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "移除附件" }));
    expect(screen.queryByRole("img")).not.toBeInTheDocument();
    expect(invoke).not.toHaveBeenCalledWith("prompt_acp_chat", expect.anything());
  });

  it("截图只在「+」菜单里：Linux 不提供，mac 从菜单发起且不发送", async () => {
    Object.defineProperty(navigator, "platform", { configurable: true, value: "Linux x86_64" });
    const { unmount } = renderComposer();
    expect(screen.queryByRole("button", { name: /截图/ })).toBeNull();
    fireEvent.keyDown(screen.getByRole("button", { name: "添加" }), { key: "ArrowDown" });
    await screen.findByRole("menu");
    expect(screen.queryByRole("menuitem", { name: "截图并附加到对话" })).toBeNull();
    unmount();

    Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
    renderComposer();
    expect(screen.queryByRole("button", { name: /截图/ })).toBeNull();
    fireEvent.keyDown(screen.getByRole("button", { name: "添加" }), { key: "ArrowDown" });
    await screen.findByRole("menu");
    fireEvent.click(screen.getByRole("menuitem", { name: "截图并附加到对话" }));
    await waitFor(() => expect(screenshotService.trigger).toHaveBeenCalledOnce());
    expect(invoke).not.toHaveBeenCalledWith("prompt_acp_chat", expect.anything());
  });
});

describe("ChatComposer `$` 技能", () => {
  it("生成中输入 `$` 仍弹出 agent 广告的技能（可排队下一条）", async () => {
    vi.mocked(invoke).mockImplementation(((command: string) =>
      Promise.resolve(command === "list_project_skills" || command === "list_user_skills" ? [] : null)) as typeof invoke);
    render(
      <TooltipProvider>
        <ChatComposer chatId={CHAT} cwd="/repo" phase="generating" generating
          availableCommands={[{ name: "ccbook:check-backend", description: "检查后端规范" }]} />
      </TooltipProvider>,
    );
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "$check" } });
    const option = await screen.findByRole("option", { name: /\$ccbook:check-backend/ });
    expect(screen.getByRole("button", { name: "停止" })).toBeInTheDocument();
    fireEvent.click(option);
    expect(screen.getByRole("textbox")).toHaveValue("/ccbook:check-backend ");
  });

  it("没有任何技能时给出提示，而不是毫无反应", async () => {
    vi.mocked(invoke).mockImplementation(((command: string) =>
      Promise.resolve(command === "list_project_skills" || command === "list_user_skills" ? [] : null)) as typeof invoke);
    renderComposer();
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "$nothing" } });
    expect(await screen.findByText("没有匹配的技能：$nothing")).toBeInTheDocument();
  });
});

describe("ChatComposer complete prompt retry", () => {
  it("retries an attachment-only turn instead of an earlier text question", async () => {
    mockInvoke(["C:\\repo\\report#100%.txt"]);
    useAgentChatStore.getState().addUserMessage(CHAT, "older question");
    const view = renderComposer();
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "" } });
    await act(async () => fireEvent.paste(screen.getByRole("textbox"), pasteData()));
    expect(await screen.findByText("report#100%.txt")).toBeInTheDocument();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "发送" })));
    const first = vi.mocked(invoke).mock.calls.find(([command]) => command === "prompt_acp_chat");
    expect(first?.[1]).toEqual({ chatId: CHAT, blocks: [{ type: "resource_link", uri: "file:///C:/repo/report%23100%25.txt", name: "report#100%.txt" }] });
    const items = useAgentChatStore.getState().chats[CHAT].items;
    const user = items[items.length - 1];
    expect(user?.type === "user" && user.text).toBe("");
    expect(user?.type === "user" && user.promptBlocks).toEqual((first?.[1] as { blocks: unknown[] }).blocks);
    act(() => useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "claude", phase: "ready" }));
    view.unmount(); renderComposer();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "重试上一轮" })));
    const calls = vi.mocked(invoke).mock.calls.filter(([command]) => command === "prompt_acp_chat");
    expect(calls).toHaveLength(2);
    expect(calls[1][1]).toEqual(calls[0][1]);
  });

  it("retains original image and resource blocks rather than rebuilding them with the current cwd", async () => {
    mockInvoke([]);
    const blocks = [
      { type: "image", mimeType: "image/png", data: "AA==" },
      { type: "resource_link", uri: "file:///old-project/source%23%3F%25.txt", name: "source#?%.txt" },
      { type: "text", text: "read @source#?%.txt and this screenshot" },
    ];
    useAgentChatStore.getState().addUserMessage(CHAT, "read @source#?%.txt and this screenshot", [
      { name: "screenshot.png", kind: "image", mimeType: "image/png", data: "AA==" },
    ], blocks);
    renderComposer();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "重试上一轮" })));
    expect(invoke).toHaveBeenCalledWith("prompt_acp_chat", { chatId: CHAT, blocks });
    const items = useAgentChatStore.getState().chats[CHAT].items;
    const user = items[items.length - 1];
    expect(user?.type === "user" && user.attachments?.[0].name).toBe("screenshot.png");
    expect(user?.type === "user" && user.promptBlocks).toEqual(blocks);
  });
});


describe("ChatComposer failed IPC recovery", () => {
  it("retains the original prompt and shows a send failure instead of losing the request", async () => {
    const error = new Error("adapter connection lost");
    vi.mocked(invoke).mockImplementation(((command: string) => command === "prompt_acp_chat"
      ? Promise.reject(error) : Promise.resolve(null)) as typeof invoke);
    renderComposer();
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "run the requested checks" } });
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "发送" })));
    const items = useAgentChatStore.getState().chats[CHAT].items;
    expect(items).toEqual([
      expect.objectContaining({ type: "notice", text: "adapter connection lost" }),
    ]);
    expect(useAgentChatStore.getState().chats[CHAT].rejectedPrompt).toMatchObject({ text: "run the requested checks", promptBlocks: [{ type: "text", text: "run the requested checks" }] });
    expect(screen.getByRole("button", { name: "重试上一轮" })).toBeEnabled();
  });

  it("keeps all attachment blocks after a retry fails so a later retry is identical", async () => {
    const blocks = [
      { type: "image", mimeType: "image/png", data: "AA==" },
      { type: "resource_link", uri: "file:///project/design%23draft.pdf", name: "design#draft.pdf" },
    ];
    const attachments = [{ name: "screen.png", kind: "image" as const, mimeType: "image/png", data: "AA==" }];
    useAgentChatStore.getState().addUserMessage(CHAT, "", attachments, blocks);
    vi.mocked(invoke).mockRejectedValueOnce("retry transport unavailable").mockResolvedValue(undefined);
    const view = renderComposer();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "重试上一轮" })));
    expect(useAgentChatStore.getState().chats[CHAT].items).toContainEqual(
      expect.objectContaining({ type: "notice", text: "retry transport unavailable" }),
    );
    const users = useAgentChatStore.getState().chats[CHAT].items.filter((item) => item.type === "user");
    expect(users).toHaveLength(1);
    expect(users[0]).toMatchObject({ text: "", attachments, promptBlocks: blocks });
    expect(useAgentChatStore.getState().chats[CHAT].rejectedPrompt).toEqual({ text: "", attachments, promptBlocks: blocks });
    act(() => useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "claude", phase: "ready" }));
    view.unmount(); renderComposer();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "重试上一轮" })));
    const calls = vi.mocked(invoke).mock.calls.filter(([command]) => command === "prompt_acp_chat");
    expect(calls.map(([, args]) => args)).toEqual([{ chatId: CHAT, blocks }, { chatId: CHAT, blocks }]);
  });

  it("does not pretend a generating turn stopped when cancel IPC fails", async () => {
    const error = new Error("cancel channel unavailable");
    useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "claude", phase: "generating" });
    useAgentChatStore.getState().appendStreamText(CHAT, "assistant", "still running");
    vi.mocked(invoke).mockImplementation(((command: string) => command === "cancel_acp_chat"
      ? Promise.reject(error) : Promise.resolve(null)) as typeof invoke);
    render(<TooltipProvider><ChatComposer chatId={CHAT} cwd="C:\\proj" phase="generating" generating availableCommands={[]} /></TooltipProvider>);
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "停止" })));
    expect(invoke).toHaveBeenCalledWith("cancel_acp_chat", { chatId: CHAT });
    expect(handleErrorSilent).toHaveBeenCalledWith(error, "cancel acp chat turn");
    expect(useAgentChatStore.getState().chats[CHAT].snapshot?.phase).toBe("generating");
    expect(useAgentChatStore.getState().chats[CHAT].items).toHaveLength(1);
    expect(screen.getByRole("button", { name: "停止" })).toBeEnabled();
  });
});

describe("ChatComposer draft attachment lifetime", () => {
  it("keeps text and file attachments across panel remounts", async () => {
    mockInvoke(["C:\\repo\\report.pdf"]);
    const view = renderComposer();
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "summarize the report" } });
    await act(async () => fireEvent.paste(screen.getByRole("textbox"), pasteData()));
    expect(await screen.findByText("report.pdf")).toBeInTheDocument();
    view.unmount(); renderComposer();
    expect(screen.getByRole("textbox")).toHaveValue("summarize the report");
    expect(screen.getByText("report.pdf")).toBeInTheDocument();
  });

  it("does not resurrect an attachment after explicit chat close", async () => {
    let resolvePaths!: (paths: string[]) => void;
    vi.mocked(invoke).mockImplementation(((command: string) => command === "read_clipboard_file_paths"
      ? new Promise<string[]>((resolve) => { resolvePaths = resolve; }) : Promise.resolve(null)) as typeof invoke);
    const view = renderComposer();
    await act(async () => fireEvent.paste(screen.getByRole("textbox"), pasteData()));
    view.unmount();
    useAgentChatStore.getState().dropChat(CHAT);
    await act(async () => resolvePaths(["C:\\repo\\late.pdf"]));
    renderComposer();
    expect(screen.queryByText("late.pdf")).toBeNull();
  });
});

describe("ChatComposer add menu", () => {
  async function choose(label: string | RegExp) {
    fireEvent.keyDown(screen.getByRole("button", { name: "添加" }), { key: "ArrowDown" });
    await screen.findByRole("menu");
    fireEvent.click(screen.getByRole("menuitem", { name: label }));
  }

  it("selects directories as references even when a directory looks like an image", async () => {
    vi.mocked(openFileDialog).mockResolvedValue(["/repo/screens.png", "/repo/source"]);
    useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "claude", phase: "ready", agentCapabilities: { promptCapabilities: { image: true } } });
    renderComposer(); await choose("文件夹");
    await waitFor(() => expect(useAgentChatDraftStore.getState().drafts[CHAT].attachments).toHaveLength(2));
    expect(openFileDialog).toHaveBeenCalledWith({ multiple: true, directory: true });
    expect(useAgentChatDraftStore.getState().drafts[CHAT].attachments[0]).toMatchObject({ name: "screens.png", path: "/repo/screens.png", kind: "file", isDirectory: true });
    expect(invoke).not.toHaveBeenCalledWith("read_acp_image_attachment", expect.anything());
    expect(invoke).not.toHaveBeenCalledWith("prompt_acp_chat", expect.anything());
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "发送" })));
    expect(invoke).toHaveBeenCalledWith("prompt_acp_chat", { chatId: CHAT, blocks: [
      { type: "resource_link", uri: "file:///repo/screens.png", name: "screens.png" },
      { type: "resource_link", uri: "file:///repo/source", name: "source" },
    ] });
  });

  it("attaches the current project explicitly without reading it or sending", async () => {
    renderComposer(); await choose(/附加当前项目/);
    expect(useAgentChatDraftStore.getState().drafts[CHAT].attachments).toEqual([
      { name: "proj", path: String.raw`C:\\proj`, kind: "file", mimeType: "", data: "", isDirectory: true },
    ]);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("keeps file selection and reports dialog failures", async () => {
    vi.mocked(openFileDialog).mockRejectedValueOnce(new Error("dialog unavailable"));
    renderComposer(); await choose("文件");
    expect(openFileDialog).toHaveBeenCalledWith({ multiple: true, directory: false });
    await waitFor(() => expect(useAgentChatStore.getState().chats[CHAT].items).toContainEqual(expect.objectContaining({ type: "notice", text: "dialog unavailable" })));
    expect(useAgentChatDraftStore.getState().drafts[CHAT]?.attachments ?? []).toHaveLength(0);
  });

  it("does not resurrect a directory attachment after closing the chat while its picker is open", async () => {
    let resolve!: (paths: string[]) => void;
    vi.mocked(openFileDialog).mockImplementationOnce(() => new Promise((done) => { resolve = done; }));
    const view = renderComposer(); await choose("文件夹");
    view.unmount(); useAgentChatStore.getState().dropChat(CHAT);
    await act(async () => resolve(["/repo/late"]));
    expect(useAgentChatDraftStore.getState().drafts[CHAT]).toBeUndefined();
  });

  it("Esc in the composer stops a generating turn, but not while idle", async () => {
    useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "claude", phase: "generating" });
    vi.mocked(invoke).mockResolvedValue(null);
    const view = render(<TooltipProvider><ChatComposer chatId={CHAT} cwd="/repo" phase="generating" generating availableCommands={[]} /></TooltipProvider>);
    // 输入法组字中的 Esc 是取消组字，不能当成停止。
    await act(async () => fireEvent.keyDown(screen.getByRole("textbox"), { key: "Escape", isComposing: true }));
    expect(invoke).not.toHaveBeenCalledWith("cancel_acp_chat", { chatId: CHAT });
    await act(async () => fireEvent.keyDown(screen.getByRole("textbox"), { key: "Escape" }));
    expect(invoke).toHaveBeenCalledWith("cancel_acp_chat", { chatId: CHAT });

    view.unmount();
    vi.mocked(invoke).mockClear();
    render(<TooltipProvider><ChatComposer chatId={CHAT} cwd="/repo" phase="ready" generating={false} availableCommands={[]} /></TooltipProvider>);
    await act(async () => fireEvent.keyDown(screen.getByRole("textbox"), { key: "Escape" }));
    expect(invoke).not.toHaveBeenCalledWith("cancel_acp_chat", { chatId: CHAT });
  });
});
