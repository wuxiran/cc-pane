// Mermaid 图画在主窗口里，图里的 `<a href>` 一点就会把整个应用窗口带走（strict 模式不去掉它）。
// 渲染后把链接都拆掉；http(s) 的记在属性上，由 MermaidBlock 交给系统浏览器打开。
const URL_ATTR = "data-external-url";

function externalUrl(raw: string | null): string | null {
  try {
    const url = new URL(raw ?? "");
    return url.protocol === "https:" || url.protocol === "http:" ? url.href : null;
  } catch {
    return null;
  }
}

export function detachMermaidLinks(svg: string): string {
  const template = document.createElement("template");
  template.innerHTML = svg;
  for (const link of template.content.querySelectorAll("a, area")) {
    const url = externalUrl(link.getAttribute("href") ?? link.getAttribute("xlink:href"));
    for (const name of ["href", "xlink:href", "target", "ping"]) link.removeAttribute(name);
    link.removeAttribute(URL_ATTR);
    if (!url) continue;
    link.setAttribute(URL_ATTR, url);
    link.setAttribute("role", "link");
    link.setAttribute("tabindex", "0");
  }
  return template.innerHTML;
}

export function mermaidLinkAt(target: EventTarget): string | null {
  return target instanceof Element ? externalUrl(target.closest(`[${URL_ATTR}]`)?.getAttribute(URL_ATTR) ?? null) : null;
}
