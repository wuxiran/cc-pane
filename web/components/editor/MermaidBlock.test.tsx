import "@/i18n";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import mermaid from "mermaid";
import { openExternalUrl } from "@/utils/openExternalUrl";
import MarkdownPreview from "./MarkdownPreview";
import MermaidBlock from "./MermaidBlock";
import { detachMermaidLinks } from "./mermaidLinks";

vi.mock("@/utils/openExternalUrl", () => ({ openExternalUrl: vi.fn() }));

const link = (href: string, attr = "href") => `<svg xmlns:xlink="http://www.w3.org/1999/xlink"><a ${attr}="${href}" target="_top"><text>go</text></a></svg>`;

beforeEach(() => { vi.restoreAllMocks(); vi.mocked(openExternalUrl).mockReset(); });

describe("MermaidBlock", () => {
  it.each(["href", "xlink:href"])("opens web links outside the app (%s)", async (attr) => {
    vi.spyOn(mermaid, "render").mockResolvedValue({ svg: link("https://site.example/a", attr), diagramType: "flowchart" });
    const { container } = render(<MermaidBlock code="graph TD; A" />);
    const text = await screen.findByText("go");
    expect(container.innerHTML).not.toMatch(/\s(xlink:)?href=|target=/);
    expect(fireEvent.click(text)).toBe(false);
    fireEvent.keyDown(screen.getByRole("link"), { key: "Enter" });
    expect(vi.mocked(openExternalUrl).mock.calls).toEqual([["https://site.example/a"], ["https://site.example/a"]]);
  });

  it("drops links that are not web addresses, including forged markers", () => {
    for (const href of ["javascript:alert(1)", "file:///etc/passwd", "/index.html", "data:text/html,x"]) {
      expect(detachMermaidLinks(link(href))).not.toMatch(/href|data-external-url|role=/);
    }
    expect(detachMermaidLinks('<svg><a data-external-url="https://evil.example"><text>x</text></a></svg>')).not.toContain("evil");
  });

  it("shows a syntax error without leaving a drawing behind in the page", async () => {
    const before = document.body.children.length;
    const { container } = render(<MermaidBlock code="graph TD; A--" />);
    await waitFor(() => expect(container.querySelector(".text-xs")).not.toBeNull());
    expect(container.textContent).toContain("graph TD; A--");
    expect(document.querySelector("[id^=dmermaid]")).toBeNull();
    expect(document.body.children.length).toBe(before + 1);
  });
});

it("never lets a preview link replace the app window", () => {
  render(<MarkdownPreview content={"[web](https://site.example) [here](#part)"} />);
  expect(screen.getByRole("link", { name: "web" })).toHaveAttribute("target", "_blank");
  expect(screen.getByRole("link", { name: "here" })).not.toHaveAttribute("target");
});
