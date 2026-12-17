import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createRef } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";

type DropHandler = (event: { payload: { type: string; paths: string[]; position: { x: number; y: number } } }) => void;
const hoisted = vi.hoisted(() => ({
  dropHandler: null as DropHandler | null,
  resolvePaste: vi.fn(),
  inside: vi.fn(() => true),
}));

vi.mock("@/services/runtime", () => ({ isTauriRuntime: () => true }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: (handler: DropHandler) => {
      hoisted.dropHandler = handler;
      return Promise.resolve(() => {
        hoisted.dropHandler = null;
      });
    },
  }),
}));
vi.mock("@/components/panes/terminalClipboard", () => ({ resolveTerminalPastePayload: hoisted.resolvePaste }));
vi.mock("@/components/panes/terminalDrop", () => ({ isDropInsideTerminalHost: hoisted.inside }));

import { composePrompt, TaskPromptInput } from "./TaskPromptInput";
import { IS_MAC } from "@/components/panes/terminalViewHelpers";
import { CLIPBOARD_INPUT_ATTR, INPUT_APP_MENU_PASTE_EVENT } from "@/utils/appMenuPaste";

function setup(onSend = vi.fn(() => true)) {
  const hostRef = createRef<HTMLDivElement>();
  render(
    <TooltipProvider>
      <div ref={hostRef} data-testid="panel">
        <TaskPromptInput dropHostRef={hostRef} onSend={onSend} />
      </div>
    </TooltipProvider>,
  );
  const box = screen.getByRole("textbox", { name: "给这个任务发消息" }) as HTMLTextAreaElement;
  return { onSend, box };
}

function textTransfer(text: string) {
  return { types: ["text/plain"], getData: (type: string) => (type === "text/plain" ? text : "") };
}

async function tauriDrop(paths: string[]) {
  await waitFor(() => expect(hoisted.dropHandler).not.toBeNull());
  act(() => hoisted.dropHandler!({ payload: { type: "drop", paths, position: { x: 10, y: 10 } } }));
}

describe("TaskPromptInput", () => {
  beforeEach(() => {
    hoisted.resolvePaste.mockReset();
    hoisted.inside.mockReturnValue(true);
  });

  it("打字回车发送，发完清空；Shift+回车不发", async () => {
    const { onSend, box } = setup();
    fireEvent.change(box, { target: { value: "继续做第二步" } });
    fireEvent.keyDown(box, { key: "Enter", shiftKey: true });
    expect(onSend).not.toHaveBeenCalled();
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(onSend).toHaveBeenCalledWith("继续做第二步"));
    await waitFor(() => expect(box.value).toBe(""));
  });

  it("输入法选词时的回车不发送", () => {
    const { onSend, box } = setup();
    fireEvent.change(box, { target: { value: "nihao" } });
    fireEvent.keyDown(box, { key: "Enter", isComposing: true });
    fireEvent.keyDown(box, { key: "Enter", keyCode: 229 });
    expect(onSend).not.toHaveBeenCalled();
  });

  it("没发出去（返回 false）时保留输入", async () => {
    const { onSend, box } = setup(vi.fn(() => false));
    fireEvent.change(box, { target: { value: "keep me" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(onSend).toHaveBeenCalled());
    expect(box.value).toBe("keep me");
  });

  it("文字拖到面板任何地方都插进输入框", () => {
    const { box } = setup();
    fireEvent.change(box, { target: { value: "看 " } });
    box.setSelectionRange(2, 2);
    fireEvent.drop(screen.getByTestId("panel"), { dataTransfer: textTransfer("这段报错") });
    expect(box.value).toBe("看 这段报错");
  });

  it("文件 / 图片拖进来变成附件，发送时附上路径（按 shell 规则加引号）", async () => {
    const { onSend, box } = setup();
    await tauriDrop(["/tmp/a b/shot.png", "/tmp/notes.md"]);
    expect(screen.getByText("shot.png")).toBeInTheDocument();
    expect(screen.getByText("notes.md")).toBeInTheDocument();
    fireEvent.change(box, { target: { value: "看看这两个" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(onSend).toHaveBeenCalledWith("看看这两个\n'/tmp/a b/shot.png' '/tmp/notes.md'"));
  });

  it("拖放落在面板外不算", async () => {
    setup();
    hoisted.inside.mockReturnValue(false);
    await tauriDrop(["/tmp/outside.png"]);
    expect(screen.queryByText("outside.png")).not.toBeInTheDocument();
  });

  it("附件可以移除；只有附件也能发", async () => {
    const { onSend, box } = setup();
    await tauriDrop(["/tmp/one.png", "/tmp/two.png"]);
    fireEvent.click(screen.getByRole("button", { name: "移除 one.png" }));
    expect(screen.queryByText("one.png")).not.toBeInTheDocument();
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(onSend).toHaveBeenCalledWith("'/tmp/two.png'"));
  });

  it("粘贴截图：存成文件后作为附件", async () => {
    hoisted.resolvePaste.mockResolvedValue({ kind: "image", text: "/shots/paste.png", filePath: "/shots/paste.png" });
    const { box } = setup();
    fireEvent.paste(box, {
      clipboardData: { types: ["Files"], items: [{ kind: "file", type: "image/png" }], getData: () => "" },
    });
    expect(await screen.findByText("paste.png")).toBeInTheDocument();
    expect(box.value).toBe("");
  });

  it("粘贴 Finder 复制的文件：剪贴板里的路径都变成附件", async () => {
    hoisted.resolvePaste.mockResolvedValue({ kind: "file", text: "/a.txt /b.pdf", filePaths: ["/a.txt", "/b.pdf"] });
    const { box } = setup();
    fireEvent.paste(box, { clipboardData: { types: [], items: [], getData: () => "" } });
    expect(await screen.findByText("a.txt")).toBeInTheDocument();
    expect(screen.getByText("b.pdf")).toBeInTheDocument();
  });

  it("纯文字粘贴走默认行为，不去读剪贴板文件", () => {
    const { box } = setup();
    fireEvent.paste(box, { clipboardData: { types: ["text/plain"], items: [{ kind: "string", type: "text/plain" }], getData: () => "hello" } });
    expect(hoisted.resolvePaste).not.toHaveBeenCalled();
  });

  it("桌面端按 ⌘V / Ctrl+V：不等网页 paste 事件，直接读系统剪贴板的文字插进去", async () => {
    hoisted.resolvePaste.mockResolvedValue({ kind: "text", text: "剪贴板里的话" });
    const { box } = setup();
    await waitFor(() => expect(box.getAttribute(CLIPBOARD_INPUT_ATTR)).toBe("true"));
    const notCancelled = fireEvent.keyDown(box, { key: "v", metaKey: IS_MAC, ctrlKey: !IS_MAC });
    expect(notCancelled).toBe(false);
    expect(hoisted.resolvePaste).toHaveBeenCalledWith(null);
    await waitFor(() => expect(box.value).toBe("剪贴板里的话"));
  });

  it("原生层转发的菜单粘贴：同样读系统剪贴板（复制的文件变成附件）", async () => {
    hoisted.resolvePaste.mockResolvedValue({ kind: "file", text: "/c.md", filePaths: ["/c.md"] });
    const { box } = setup();
    await waitFor(() => expect(box.getAttribute(CLIPBOARD_INPUT_ATTR)).toBe("true"));
    act(() => {
      box.dispatchEvent(new CustomEvent(INPUT_APP_MENU_PASTE_EVENT));
    });
    expect(await screen.findByText("c.md")).toBeInTheDocument();
  });

  it("composePrompt：正文在前，路径另起一行（shell 引号）", () => {
    expect(composePrompt("  hi  ", ["/x y.png", "/z"])).toBe("hi\n'/x y.png' '/z'");
    expect(composePrompt("", [])).toBe("");
  });
});
