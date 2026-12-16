#!/usr/bin/env node
// 防回退检查：适配器之外按 CLI 类型写死的分支只许减少，不许增加（docs/124）。
//   node scripts/check-cli-leaks.mjs            与基线比较，超出即失败
//   node scripts/check-cli-leaks.mjs --update   迁移后把基线收紧到现状
//   node scripts/check-cli-leaks.mjs --list <path>   列出某个文件的命中行
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const BASELINE = join(ROOT, "scripts", "cli-leaks-baseline.json");
const CRATES = [
  "cc-panes-core", "cc-panes-orchestrator", "cc-panes-web", "cc-panes-daemon",
  "cc-panes-api", "cc-panes-cli-hook", "cc-panes-ctl", "src-tauri",
];
const IDS =
  "claude|codex|gemini|kimi|opencode|cursor|grok|pi|omp|jcode|antigravity|kiro|fx|muse|freehand";
// 枚举变体（None / ALL 不代表某个具体 CLI）、match 分支与相等比较里的 CLI id 字面量。
const LEAK = new RegExp(
  `\\bCliTool::(?!None\\b|ALL\\b)[A-Z][a-z]\\w*|"(?:${IDS})"(?=\\s*(?:=>|\\|(?!\\|)))|[!=]=\\s*(?:Some\\()?"(?:${IDS})"`,
  "g",
);

/** 去掉整行注释与 `#[cfg(test)] mod x { … }`，保留行号。 */
export function productionLines(source) {
  const lines = source.split(/\r?\n/);
  const kept = [];
  for (let i = 0; i < lines.length; i += 1) {
    const test = /^(\s*)#\[cfg\((?:all\()?test\b/.exec(lines[i]);
    if (test) {
      let j = i + 1;
      while (j < lines.length && /^\s*#\[/.test(lines[j])) j += 1;
      if (/^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{/.test(lines[j] ?? "")) {
        // rustfmt 保证闭合大括号与属性同缩进
        while (j < lines.length && lines[j] !== `${test[1]}}`) j += 1;
        i = j;
        continue;
      }
    }
    if (!/^\s*\/\//.test(lines[i])) kept.push([i + 1, lines[i]]);
  }
  return kept;
}

export function findLeaks(source) {
  return productionLines(source).flatMap(([line, text]) =>
    [...text.matchAll(LEAK)].map(() => ({ line, text: text.trim() })),
  );
}

function rustFiles(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return entry.name === "tests" ? [] : rustFiles(path);
    return /\.rs$/.test(entry.name) && !/(?:^|_)(?:tests?|test_support)\.rs$/.test(entry.name)
      ? [path]
      : [];
  });
}

function scan() {
  const counts = {};
  for (const crate of CRATES) {
    for (const file of rustFiles(join(ROOT, crate, "src"))) {
      const count = findLeaks(readFileSync(file, "utf8")).length;
      if (count) counts[relative(ROOT, file).split(sep).join("/")] = count;
    }
  }
  return Object.fromEntries(Object.entries(counts).sort(([a], [b]) => (a < b ? -1 : 1)));
}

export function compare(baseline, current) {
  const files = [...new Set([...Object.keys(baseline), ...Object.keys(current)])].sort();
  const delta = files.map((file) => [file, baseline[file] ?? 0, current[file] ?? 0]);
  return {
    grown: delta.filter(([, before, now]) => now > before),
    shrunk: delta.filter(([, before, now]) => now < before),
  };
}

function main(args) {
  if (args[0] === "--list") {
    for (const { line, text } of findLeaks(readFileSync(join(ROOT, args[1]), "utf8"))) {
      console.log(`${args[1]}:${line}: ${text}`);
    }
    return 0;
  }
  const current = scan();
  const total = Object.values(current).reduce((sum, count) => sum + count, 0);
  if (args[0] === "--update") {
    writeFileSync(BASELINE, `${JSON.stringify(current, null, 2)}\n`);
    console.log(`baseline updated: ${total} in ${Object.keys(current).length} files`);
    return 0;
  }
  const { grown, shrunk } = compare(JSON.parse(readFileSync(BASELINE, "utf8")), current);
  for (const [file, before, now] of grown) {
    console.error(`${file}: ${before} -> ${now}  (node scripts/check-cli-leaks.mjs --list ${file})`);
  }
  if (grown.length) {
    console.error(
      "\n适配器之外新增了按 CLI 写死的分支。请把这份知识声明到 cc-cli-adapters（见 docs/124）。\n" +
        "只是把代码原样搬到别的文件时，用 --update 更新基线，并在 PR 里说明。",
    );
    return 1;
  }
  console.log(`cli leaks: ${total}, none added`);
  if (shrunk.length) console.log(`${shrunk.length} file(s) improved; run with --update to tighten`);
  return 0;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  process.exit(main(process.argv.slice(2)));
}
