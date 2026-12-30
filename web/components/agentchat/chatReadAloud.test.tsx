import "@/i18n";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { speechPieces, stopReadAloud } from "./chatReadAloud";
import ReadAloudButton from "./ReadAloudButton";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

class FakeUtterance {
  voice: SpeechSynthesisVoice | null = null;
  lang = "";
  onend: (() => void) | null = null;
  onerror: ((event: { error: string }) => void) | null = null;
  constructor(public text: string) {}
}
const voice = (name: string, lang: string, localService = true, isDefault = false) =>
  ({ name, lang, localService, default: isDefault, voiceURI: name }) as SpeechSynthesisVoice;

let voices: SpeechSynthesisVoice[] = [];
let queue: FakeUtterance[] = [];
let voicesChanged: () => void = () => {};
const CHAT = "speech-chat";
let turnIds: string[] = [];

function setup(texts: string[]) {
  const chatStore = useAgentChatStore;
  for (const text of texts) {
    chatStore.getState().addUserMessage(CHAT, "q");
    chatStore.getState().appendStreamText(CHAT, "assistant", text);
  }
  turnIds = chatStore.getState().chats[CHAT].items.filter((item) => item.type === "assistant").map((item) => item.id);
  render(<TooltipProvider>{texts.map((text, index) => <ReadAloudButton key={index} chatId={CHAT} turnId={turnIds[index]} text={text} />)}</TooltipProvider>);
  // 模块只监听一次 voiceschanged，之后的用例靠它刷新可用状态。
  act(() => voicesChanged());
  return chatStore;
}

beforeEach(() => {
  useAgentChatStore.setState({ chats: {} });
  voices = [voice("Online", "en-US", false, true), voice("Albert", "en-US"), voice("Samantha", "en-US"), voice("Tingting", "zh-CN")];
  queue = [];
  vi.stubGlobal("SpeechSynthesisUtterance", FakeUtterance);
  vi.stubGlobal("speechSynthesis", {
    getVoices: () => voices,
    speak: (utterance: FakeUtterance) => queue.push(utterance),
    cancel: vi.fn(() => { queue = []; }),
    addEventListener: (_: string, handler: () => void) => { voicesChanged = handler; },
  });
});
afterEach(() => { act(() => stopReadAloud()); vi.unstubAllGlobals(); });

const buttons = () => screen.queryAllByRole("button", { name: "朗读" });

describe("read aloud", () => {
  it("reads prose without code blocks, using an offline voice in the reply's language", () => {
    setup(["**Hello** there.\n\n```js\nsecret()\n```\n\nBye.", "你好，这是 API 说明。"]);
    fireEvent.click(buttons()[0]);
    expect(queue.map((item) => item.text)).toEqual(["Hello there.", "Bye."]);
    expect(queue[0].voice?.name).toBe("Samantha");
    fireEvent.click(buttons()[0]);
    expect(queue.map((item) => item.voice?.name)).toEqual(["Tingting"]);
    expect(screen.getAllByRole("button", { name: "停止朗读" })).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "停止朗读" }));
    expect(queue).toEqual([]);
    expect(buttons()).toHaveLength(2);
  });

  it("resets after the last piece, and ignores a late end from a stopped reply", () => {
    setup(["One. ", "Two."]);
    fireEvent.click(buttons()[0]);
    const first = queue[0];
    fireEvent.click(buttons()[0]);
    act(() => first.onend?.());
    expect(screen.getByRole("button", { name: "停止朗读" })).toBeInTheDocument();
    act(() => queue[0].onend?.());
    expect(screen.queryByRole("button", { name: "停止朗读" })).toBeNull();
  });

  it("stops when the chat closes", () => {
    const chatStore = setup(["Hello."]);
    fireEvent.click(buttons()[0]);
    act(() => chatStore.getState().pushNotice(CHAT, "still open"));
    expect(queue).toHaveLength(1);
    act(() => chatStore.getState().dropChat(CHAT));
    expect(queue).toEqual([]);
  });

  it("stays hidden without offline voices and appears when they load", () => {
    voices = [voice("Online", "en-US", false, true)];
    setup(["Hello."]);
    expect(buttons()).toHaveLength(0);
    voices = [voice("Samantha", "en-US")];
    act(() => voicesChanged());
    expect(buttons()).toHaveLength(1);
  });

  it("stays hidden without the API, and for replies that are only code", () => {
    setup(["```\ncode only\n```"]);
    expect(buttons()).toHaveLength(0);
    vi.unstubAllGlobals();
    setup(["Hello."]);
    expect(buttons()).toHaveLength(0);
  });

  it("splits long text without losing any of it", () => {
    const text = `${"word ".repeat(100)}end. ${"长".repeat(450)}`;
    const pieces = speechPieces(text);
    expect(Math.max(...pieces.map((piece) => piece.length))).toBeLessThanOrEqual(200);
    expect(pieces.join("").replace(/\s/g, "")).toBe(text.replace(/\s/g, ""));
  });
});

