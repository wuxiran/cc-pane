import { describe, expect, it } from "vitest";
import type { PluginInfo, PluginManifest } from "@/types/plugin";
import { localized, matchesQuery, rowStatus, splitPlugins } from "./pluginLibraryModel";

const manifest = (over: Partial<PluginManifest> = {}): PluginManifest => ({
  id: "edge-glow",
  apiVersion: 1,
  name: "边缘光",
  version: "1.0.0",
  description: "等你时窗口边缘发光",
  author: "CC-Panes",
  permissions: ["ui", "sessions"],
  locales: { en: { name: "Edge glow", description: "Glow when waiting" } },
  entries: { web: "web.js", styles: [] },
  ...over,
});

const plugin = (over: Partial<PluginInfo> = {}): PluginInfo => ({
  id: "edge-glow",
  source: "installed",
  manifest: manifest(),
  enabled: true,
  error: null,
  dir: "/p/edge-glow",
  ...over,
});

describe("pluginLibraryModel", () => {
  it("picks the locale for the UI language and falls back to the manifest", () => {
    expect(localized(manifest(), "x", "en")).toEqual({ name: "Edge glow", description: "Glow when waiting" });
    expect(localized(manifest(), "x", "zh")).toEqual({ name: "边缘光", description: "等你时窗口边缘发光" });
    expect(localized(null, "broken", "en")).toEqual({ name: "broken", description: "" });
  });

  it("splits installed plugins from valid examples", () => {
    const list = [
      plugin(),
      plugin({ id: "demo", source: "example" }),
      plugin({ id: "bad-demo", source: "example", error: "x" }),
    ];
    const { installed, examples } = splitPlugins(list);
    expect(installed.map((p) => p.id)).toEqual(["edge-glow"]);
    expect(examples.map((p) => p.id)).toEqual(["demo"]);
  });

  it("derives the row status from manifest errors, the switch and the runtime", () => {
    expect(rowStatus(plugin({ error: "坏了" }), { status: "active" })).toEqual({ kind: "invalid", message: "坏了" });
    expect(rowStatus(plugin({ enabled: false }), undefined)).toEqual({ kind: "off" });
    expect(rowStatus(plugin(), { status: "error", error: "boom" })).toEqual({ kind: "crashed", message: "boom" });
    expect(rowStatus(plugin(), { status: "active" })).toEqual({ kind: "active" });
    expect(rowStatus(plugin(), undefined)).toEqual({ kind: "loading" });
  });

  it("searches id, localized name, description and author", () => {
    expect(matchesQuery(plugin(), "GLOW", "en")).toBe(true);
    expect(matchesQuery(plugin(), "边缘", "zh")).toBe(true);
    expect(matchesQuery(plugin(), "cc-panes", "zh")).toBe(true);
    expect(matchesQuery(plugin(), "nope", "zh")).toBe(false);
    expect(matchesQuery(plugin(), "  ", "zh")).toBe(true);
  });
});
