import { describe, expect, it } from "vitest";
import type { SettingsPaneDefinition } from "./settingsRegistry";
import { searchSettings } from "./settingsSearch";
import { Terminal } from "lucide-react";

// 冻结：用例不得改写共享字典（曾有用例直接改 fontKeywords，导致乱序时
// "cjk" 用例失败）。需要不同文案的用例用 translateWith 局部覆写。
const dictionary: Readonly<Record<string, string>> = Object.freeze({
  terminal: "Terminal",
  fontSize: "Font size",
  fontHint: "Choose a readable terminal font",
  fontKeywords: "typography CJK",
  notification: "Notifications",
  notifyExit: "Notify on exit",
});

const panes: SettingsPaneDefinition[] = [
  {
    id: "terminal",
    icon: Terminal,
    titleKey: "terminal",
    page: "terminal",
    searchEntries: [{
      id: "font",
      titleKey: "fontSize",
      descriptionKey: "fontHint",
      keywordsKey: "fontKeywords",
      targetSectionId: "terminal-font",
    }],
  },
  {
    id: "notification",
    icon: Terminal,
    titleKey: "notification",
    page: "notifications",
    searchEntries: [{
      id: "exit",
      titleKey: "notifyExit",
      targetSectionId: "notification-exit",
    }],
  },
];

const translateWith = (overrides: Record<string, string>) => {
  const merged: Record<string, string> = { ...dictionary, ...overrides };
  return (key: string) => merged[key] ?? key;
};
const translate = translateWith({});

describe("settings search", () => {
  it("returns no results for an empty query", () => {
    expect(searchSettings(panes, translate, "  ")).toEqual([]);
  });

  it.each([
    ["terminal", "pane", 900],
    ["font size", "entry", 700],
    ["readable", "description", 500],
    ["cjk", "keywords", 300],
  ] as const)("scores %s matches at the %s layer", (query, layer, score) => {
    expect(searchSettings(panes, translate, query)[0]).toMatchObject({ layer, score });
  });

  it("orders stronger layers before weaker layers", () => {
    const results = searchSettings(
      panes,
      translateWith({ fontKeywords: "notifications" }),
      "notifications",
    );
    expect(results.map((result) => result.layer)).toEqual(["pane", "keywords"]);
  });
});
