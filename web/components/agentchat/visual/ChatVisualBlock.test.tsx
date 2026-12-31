import "@/i18n";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import ChatMarkdown from "../ChatMarkdown";
import { CHAT_VISUAL_MESSAGE } from "./chatVisualDocument";
import { CHAT_VISUAL_MAX_HEIGHT } from "./ChatVisualBlock";
import { CHAT_VISUAL_READY_TIMEOUT_MS } from "./ChatVisualFrame";
import { CHAT_VISUAL_MAX_BYTES } from "./chatVisualSource";
import { MAX_LIVE_VISUAL_FRAMES } from "./visualFrameBudget";
import i18n from "@/i18n";

vi.mock("@/components/editor/MermaidBlock", () => ({
  default: ({ code }: { code: string }) => <div data-testid="mermaid">{code}</div>,
}));

const fence = (body: string, language = "html-preview") => `\`\`\`${language}\n${body}\n\`\`\``;
const frames = () => Array.from(document.querySelectorAll("iframe"));
const t = (key: string) => i18n.getFixedT(null, "chatVisual")(key as never) as string;

function reportHeight(iframe: HTMLIFrameElement, height: number) {
  const frameId = /data-frame-id="([^"]+)"/.exec(iframe.srcdoc)![1];
  act(() => {
    window.dispatchEvent(new MessageEvent("message", {
      source: iframe.contentWindow, origin: "null", data: { type: CHAT_VISUAL_MESSAGE, frameId, height },
    }));
  });
}

afterEach(() => vi.useRealTimers());

describe("inline visuals in ChatMarkdown", () => {
  it("renders the dedicated fence in a locked-down frame", () => {
    render(<ChatMarkdown text={fence("<p>chart</p>")} />);
    const [iframe] = frames();
    expect(iframe).toHaveAttribute("sandbox", "allow-scripts");
    expect(iframe.srcdoc).toContain("<p>chart</p>");
    expect(iframe.srcdoc).toContain("default-src 'none'");
  });

  it("stays code while streaming, then keeps one frame through later text", () => {
    const source = "Intro\n\n```html-preview\n<p>chart</p>";
    const { rerender } = render(<ChatMarkdown text={source} streaming />);
    expect(frames()).toHaveLength(0);
    rerender(<ChatMarkdown text={`${source}\n\`\`\``} streaming />);
    expect(frames()).toHaveLength(0);
    rerender(<ChatMarkdown text={`${source}\n\`\`\`\n`} streaming />);
    const [iframe] = frames();
    expect(iframe).toBeDefined();
    const { srcdoc } = iframe;
    for (const tail of ["\nMore", "\nMore text", "\nMore text\n\n```ts\nconst a"]) {
      rerender(<ChatMarkdown text={`${source}\n\`\`\`\n${tail}`} streaming />);
    }
    rerender(<ChatMarkdown text={`${source}\n\`\`\`\n\nMore text`} />);
    expect(frames()[0]).toBe(iframe);
    expect(iframe.srcdoc).toBe(srcdoc);
  });

  it("leaves a cut-off fence as code after the turn ends", () => {
    const { container } = render(<ChatMarkdown text={"```html-preview\n<p>half"} />);
    expect(frames()).toHaveLength(0);
    expect(container.querySelector("pre")).toHaveTextContent("<p>half");
  });

  it("keeps ordinary html as code until Preview is pressed, and toggles back", () => {
    const { container } = render(<ChatMarkdown text={fence("<p>x</p>", "html")} />);
    expect(frames()).toHaveLength(0);
    expect(container.querySelector("pre")).toHaveTextContent("<p>x</p>");
    fireEvent.click(screen.getByRole("button", { name: t("showPreview") }));
    expect(frames()).toHaveLength(1);
    // 代码只是藏起来：查找按源码计数，DOM 里要留着。
    expect(container.querySelector("pre")).not.toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: t("showCode") }));
    expect(frames()).toHaveLength(0);
  });

  it("follows the reported height up to the cap and ignores a hidden tab's zero", () => {
    render(<ChatMarkdown text={fence("<p>height</p>")} />);
    const [iframe] = frames();
    reportHeight(iframe, 180);
    expect(iframe.style.height).toBe("180px");
    reportHeight(iframe, 0);
    expect(iframe.style.height).toBe("180px");
    reportHeight(iframe, 9000);
    expect(iframe.style.height).toBe(`${CHAT_VISUAL_MAX_HEIGHT}px`);
  });

  it("expands into a dialog and copies the original source", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: { writeText } }));
    render(<ChatMarkdown text={fence('<p onclick="a()">x</p>')} />);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: t("copy") })); });
    expect(writeText).toHaveBeenCalledWith('<p onclick="a()">x</p>');
    vi.unstubAllGlobals();
    fireEvent.click(screen.getByRole("button", { name: t("expand") }));
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    expect(frames()).toHaveLength(2);
  });

  it("explains removed scripts and web resources", () => {
    render(<ChatMarkdown text={fence('<p>x</p><script>1</script><img src="https://evil.test/a.png">')} />);
    expect(screen.getByText(`${t("noScripts")} ${t("noRemote")}`)).toBeInTheDocument();
  });

  it("shows the code with a reason when content is too large or empty", () => {
    const { container, unmount } = render(<ChatMarkdown text={fence("x".repeat(CHAT_VISUAL_MAX_BYTES + 1))} />);
    expect(screen.getByRole("alert")).toHaveTextContent(t("error.tooLarge"));
    expect(container.querySelector("pre")).not.toBeNull();
    expect(frames()).toHaveLength(0);
    unmount();
    render(<ChatMarkdown text={fence("<script>1</script>")} />);
    expect(screen.getByRole("alert")).toHaveTextContent(t("error.empty"));
  });

  it("offers a retry when the frame never answers", () => {
    vi.useFakeTimers();
    render(<ChatMarkdown text={fence("<p>silent</p>")} />);
    act(() => { vi.advanceTimersByTime(CHAT_VISUAL_READY_TIMEOUT_MS + 1); });
    expect(frames()).toHaveLength(0);
    expect(screen.getByRole("alert")).toHaveTextContent(t("error.failed"));
    fireEvent.click(screen.getByRole("button", { name: t("retry") }));
    expect(frames()).toHaveLength(1);
  });

  it("removes a frame that navigates away", () => {
    render(<ChatMarkdown text={fence("<p>nav</p>")} />);
    const [iframe] = frames();
    fireEvent.load(iframe);
    fireEvent.load(iframe);
    expect(frames()).toHaveLength(0);
    expect(screen.getByRole("alert")).toBeInTheDocument();
  });

  it("caps live frames and shows the rest on request", () => {
    const text = Array.from({ length: MAX_LIVE_VISUAL_FRAMES + 2 }, (_, index) => fence(`<p>${index}</p>`)).join("\n\n");
    render(<ChatMarkdown text={text} />);
    expect(frames()).toHaveLength(MAX_LIVE_VISUAL_FRAMES);
    fireEvent.click(screen.getAllByRole("button", { name: t("load") })[0]);
    expect(frames()).toHaveLength(MAX_LIVE_VISUAL_FRAMES);
  });

  it("renders mermaid only once its fence is complete", () => {
    const { rerender } = render(<ChatMarkdown text={"```mermaid\ngraph TD"} streaming />);
    expect(screen.queryByTestId("mermaid")).toBeNull();
    rerender(<ChatMarkdown text={fence("graph TD", "mermaid")} />);
    expect(screen.getByTestId("mermaid")).toHaveTextContent("graph TD");
  });
});
