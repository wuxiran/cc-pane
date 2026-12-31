// 聊天 markdown 的 `<pre>`：mermaid 与 HTML/SVG 围栏写完后换成图，其余原样。
// 必须是模块级组件：若在 ChatMarkdown 里内联，每来一段文字组件身份都会变，iframe 会被反复重建。
import { createContext, useContext, type ComponentProps } from "react";
import type { ExtraProps } from "react-markdown";
import MermaidBlock from "@/components/editor/MermaidBlock";
import ChatVisualBlock from "./ChatVisualBlock";
import { fenceKind, isFenceClosed, readFence } from "./chatVisualSource";

export const ChatFenceContext = createContext({ source: "", streaming: false });

export default function ChatPre({ node, children, ...props }: ComponentProps<"pre"> & ExtraProps) {
  const { source, streaming } = useContext(ChatFenceContext);
  const plain = <pre {...props}>{children}</pre>;
  const { language, code } = readFence(node);
  const kind = fenceKind(language);
  if (!kind || !code.trim() || !isFenceClosed(node, source, streaming)) return plain;
  if (kind === "mermaid") return <div data-chat-find-skip className="contents"><MermaidBlock code={code} /></div>;
  return <ChatVisualBlock code={code} autoPreview={kind === "auto"}>{plain}</ChatVisualBlock>;
}
