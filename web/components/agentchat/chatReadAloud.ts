// 朗读回复：只用系统自带的离线语音，文字不离开本机。同一时间只读一条。
import { create } from "zustand";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { handleErrorSilent } from "@/utils/errorHandler";
import { BLOCK_BREAK, markdownPlainText } from "./chatPlainText";

interface ReadAloudState {
  /** 有可用的离线语音。 */
  available: boolean;
  speaking: { chatId: string; turnId: string } | null;
}

export const useReadAloudStore = create<ReadAloudState>(() => ({ available: false, speaking: null }));

const MAX_PIECE = 200;

/** 去掉代码块，按段落和句子切成小段；整篇一次交给语音引擎，有的平台会中途断掉。 */
export function speechPieces(markdown: string): string[] {
  const pieces: string[] = [];
  for (const block of markdownPlainText(markdown, { skipCodeBlocks: true }).split(BLOCK_BREAK)) {
    let current = "";
    for (const sentence of block.replace(/\s+/g, " ").trim().match(/[^.!?。！？；]+(?:[.!?。！？；]+|$)|[.!?。！？；]+/g) ?? []) {
      if (current && current.length + sentence.length > MAX_PIECE) { pieces.push(current); current = ""; }
      current += sentence;
      while (current.length > MAX_PIECE) {
        const space = current.lastIndexOf(" ", MAX_PIECE);
        const cut = space > 0 ? space : MAX_PIECE;
        pieces.push(current.slice(0, cut));
        current = current.slice(cut);
      }
    }
    if (current) pieces.push(current);
  }
  return pieces.map((piece) => piece.trim()).filter((piece) => /[\p{L}\p{N}]/u.test(piece));
}

/** 除代码块外还有没有可读的内容（决定按钮出不出现，不做完整解析）。 */
export function hasSpeakableText(markdown: string): boolean {
  return /[\p{L}\p{N}]/u.test(markdown.replace(/^ {0,3}(`{3,}|~{3,})[^\n]*\n[\s\S]*?(?:^ {0,3}\1[`~]*[ \t]*$|$(?![\s\S]))/gm, ""));
}

function textLanguage(text: string): string {
  const count = (pattern: RegExp) => text.match(pattern)?.length ?? 0;
  if (count(/[\u3040-\u30ff]/g) > 0) return "ja";
  if (count(/[\uac00-\ud7af]/g) > 0) return "ko";
  // 一个汉字约等于一个词，中英混排时按词数比。
  if (count(/[\u4e00-\u9fff]/g) > count(/[A-Za-z]+/g) / 2) return "zh";
  const ui = navigator.language.slice(0, 2).toLowerCase();
  return ["ja", "ko", "zh"].includes(ui) ? "en" : ui;
}

const speech = (): SpeechSynthesis | null =>
  typeof window !== "undefined" && "speechSynthesis" in window && typeof SpeechSynthesisUtterance === "function"
    ? window.speechSynthesis : null;

/** localService=false 的语音（如 Edge 的 Online 语音）会把文字发到云端，一律不用。 */
const localVoices = () => speech()?.getVoices().filter((voice) => voice.localService) ?? [];

// macOS 的英文语音按字母排，前面几个是搞怪音色；没有系统默认可用时先挑这些正常的。
const PLAIN_VOICES = /samantha|daniel|ting-?ting|mei-?jia|kyoko|yuna|zira|david|huihui|haruka|heami/i;

export function pickVoice(voices: SpeechSynthesisVoice[], language: string): SpeechSynthesisVoice | null {
  const matching = voices.filter((voice) => voice.lang.slice(0, 2).toLowerCase() === language);
  const region = matching.filter((voice) => voice.lang.replace("_", "-") === (language === "zh" ? "zh-CN" : navigator.language));
  const pool = region.length > 0 ? region : matching;
  return pool.find((voice) => voice.default) ?? pool.find((voice) => PLAIN_VOICES.test(voice.name)) ?? pool[0]
    ?? voices.find((voice) => voice.default) ?? voices[0] ?? null;
}

let session: { utterances: SpeechSynthesisUtterance[]; unsubscribe: () => void } | null = null;

export function stopReadAloud(): void {
  if (!session) return;
  const ended = session;
  session = null;
  ended.unsubscribe();
  useReadAloudStore.setState({ speaking: null });
  speech()?.cancel();
}

/** 返回 false = 没读起来。`onError` 只在读到一半出错时调用，主动停止不算。 */
export function startReadAloud(chatId: string, turnId: string, markdown: string, onError: () => void): boolean {
  stopReadAloud();
  const synthesis = speech();
  const pieces = speechPieces(markdown);
  const voice = pickVoice(localVoices(), textLanguage(pieces.join(" ")));
  if (!synthesis || !voice || pieces.length === 0) return false;
  // 会话对象要一直引用着这些 utterance，否则 Chromium 会回收掉，结束事件就不来了。
  const utterances = pieces.map((piece) => {
    const utterance = new SpeechSynthesisUtterance(piece);
    utterance.voice = voice;
    utterance.lang = voice.lang;
    utterance.onerror = (event) => {
      if (session !== current) return;
      stopReadAloud();
      if (event.error === "canceled" || event.error === "interrupted") return;
      handleErrorSilent(new Error(event.error), "read chat reply aloud");
      onError();
    };
    return utterance;
  });
  const current = {
    utterances,
    // 关闭对话、或会话重载后这条回复不在了，就停下；只是切走标签继续读。
    unsubscribe: useAgentChatStore.subscribe((state) => {
      if (!state.chats[chatId]?.items.some((item) => item.id === turnId)) stopReadAloud();
    }),
  };
  utterances[utterances.length - 1].onend = () => { if (session === current) stopReadAloud(); };
  session = current;
  useReadAloudStore.setState({ speaking: { chatId, turnId } });
  utterances.forEach((utterance) => synthesis.speak(utterance));
  return true;
}

let watching = false;

/** 语音列表可能晚到（Chromium 异步加载），到了再把按钮放出来。 */
export function watchReadAloudVoices(): void {
  const synthesis = speech();
  if (watching || !synthesis) return;
  watching = true;
  const refresh = () => {
    const available = localVoices().length > 0;
    if (useReadAloudStore.getState().available !== available) useReadAloudStore.setState({ available });
  };
  // 旧 WebKit 的 speechSynthesis 不是 EventTarget。
  if (typeof synthesis.addEventListener === "function") synthesis.addEventListener("voiceschanged", refresh);
  else (synthesis as SpeechSynthesis).onvoiceschanged = refresh;
  window.addEventListener("pagehide", stopReadAloud);
  refresh();
}
