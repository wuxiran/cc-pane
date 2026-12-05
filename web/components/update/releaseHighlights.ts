import { summarizeReleaseNotes } from "@/services/updaterService";

export type ReleaseSectionKind = "added" | "improved" | "fixed";

export interface ReleaseSection {
  kind: ReleaseSectionKind;
  /** 只取前几条的「粗体导语」，不渲染原文 markdown */
  items: string[];
  /** 该分区的条目总数（含未展示的） */
  total: number;
}

export interface ReleaseHighlights {
  summary: string;
  sections: ReleaseSection[];
}

// 中文标题用 \u 转义写：这是 CHANGELOG 标题的匹配规则而非界面文案，不该计入 noRawText 棘轮。
// \u65b0\u589e=新增 \u6539\u8fdb=改进 \u4f18\u5316=优化 \u4fee\u590d=修复
const SECTION_PATTERNS: Array<[ReleaseSectionKind, RegExp]> = [
  ["added", /^(\u65b0\u589e|added|new|features?)$/i],
  ["improved", /^(\u6539\u8fdb|\u4f18\u5316|improved|improvements?|changed)$/i],
  ["fixed", /^(\u4fee\u590d|fixed|fixes|bug ?fixes)$/i],
];

const SECTION_ORDER: ReleaseSectionKind[] = ["added", "improved", "fixed"];

function sectionKind(heading: string): ReleaseSectionKind | null {
  const text = heading.replace(/^#+\s*/, "").replace(/[*_`]/g, "").trim();
  for (const [kind, pattern] of SECTION_PATTERNS) {
    if (pattern.test(text)) return kind;
  }
  return null;
}

function stripInlineMarkdown(text: string): string {
  return text
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/[*_`]+/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

/**
 * 条目导语：有 `**粗体**` 开头就只要粗体部分（CHANGELOG 惯例「**标题**：细节」）；
 * 没有粗体的短条目退回整句纯文本并截断。
 */
function bulletLead(text: string, maxChars: number): string {
  const bold = /^\*\*(.+?)\*\*/.exec(text.trim());
  const lead = bold ? stripInlineMarkdown(bold[1] ?? "") : stripInlineMarkdown(text);
  const trimmed = lead.replace(/[：:。.，,；;\s]+$/, "");
  return trimmed.length > maxChars ? `${trimmed.slice(0, maxChars).trimEnd()}…` : trimmed;
}

/**
 * 把发布正文解析成更新弹框要的「亮点」。
 *
 * 发布正文 = CHANGELOG 整节 + `---` 之后的各平台安装说明（xattr 等）。只看分隔线之前：
 * 摘要段 + 新增/改进/修复 三个分区各自前几条顶层列表项的粗体导语。安装说明一律不显示。
 */
export function parseReleaseHighlights(
  body: string | null | undefined,
  maxItemsPerSection = 3,
  maxLeadChars = 48,
): ReleaseHighlights {
  if (!body) return { summary: "", sections: [] };
  const beforeRule = body.split(/\n\s*(?:---|\*\*\*|___)\s*(?:\n|$)/)[0] ?? "";
  const collected = new Map<ReleaseSectionKind, string[]>();
  let current: ReleaseSectionKind | null = null;

  for (const line of beforeRule.split(/\r?\n/)) {
    if (/^#{1,6}\s/.test(line)) {
      current = sectionKind(line);
      continue;
    }
    if (!current) continue;
    // 只认顶层条目；缩进的子条目是细节，不进弹框
    const bullet = /^[-*+]\s+(.*)$/.exec(line);
    if (!bullet) continue;
    const lead = bulletLead(bullet[1] ?? "", maxLeadChars);
    if (!lead) continue;
    const list = collected.get(current) ?? [];
    list.push(lead);
    collected.set(current, list);
  }

  const sections = SECTION_ORDER.flatMap((kind) => {
    const items = collected.get(kind);
    if (!items?.length) return [];
    return [{ kind, items: items.slice(0, maxItemsPerSection), total: items.length }];
  });

  return { summary: summarizeReleaseNotes(body, 220), sections };
}

/** GitHub Release 页面（tag 形如 v0.13.8） */
export function releasePageUrl(version: string): string {
  return `https://github.com/wuxiran/cc-pane/releases/tag/v${version.replace(/^v/i, "")}`;
}
