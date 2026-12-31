import { afterEach, describe, expect, it } from "vitest";
import { useContextUsageStore } from "@/stores/useContextUsageStore";
import "@/stores/useSessionCostStore";
import { useTaskQueueStore } from "@/stores/useTaskQueueStore";
import { useTerminalInputActivityStore } from "@/stores/useTerminalInputActivityStore";
import "@/stores/useTerminalRestoreLogStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { asPtySessionId } from "@/types/ids";
import type { TerminalStatusInfo } from "@/types";
import {
  disposeSessionScopedResources,
  registeredSessionScopedResourceNames,
} from "./sessionScopedResources";

const STORE_MODULES = import.meta.glob("../../stores/*.ts", {
  query: "?raw",
  import: "default",
  eager: true,
}) as Record<string, string>;

const REGISTERED_SESSION_MAP_STORES = {
  "useContextUsageStore.ts": "contextUsage",
  "useSessionCostStore.ts": "sessionCost",
  "useTaskQueueStore.ts": "taskQueue",
  "useTerminalStatusStore.ts": "terminalStatus",
} as const;

const MAP_STORE_EXEMPTIONS = {
  "agentChatEvents.ts":
    "chunk buffer keyed by ACP chatId (= tab id), not ptySessionId; disposed via tabLifecycle agent-chat onClosed -> dropAgentChatState",
  "agentChatTranscript.ts":
    "in-flight transcript save chains keyed by ACP session id, not ptySessionId; each entry removes itself when its write settles",
  "useAgentChatDraftStore.ts":
    "composer draft keyed by ACP chatId (= tab id); disposed by dropAgentChatState on explicit chat close",
  "useChatDraftStashStore.ts":
    "one-off read of the persisted draft stash, shared by all chats; not keyed by ptySessionId",
  "useFileTreeStore.ts": "local file-tree node index, not keyed by sessionId",
  "useMcpStore.ts":
    "request generations keyed by MCP workspace/project target, not ptySessionId; invalidated by clear",
  "orchestratorProjection.ts": "temporary task-binding tree node index, keyed by binding id rather than PTY sessionId",
  "useShortcutsStore.ts": "shortcut action registry, not keyed by sessionId",
  "useSessionOwnershipStore.ts":
    "live TerminalView mount instances keyed by mount token, not ptySessionId; each entry is removed on unmount",
  "useTodoStore.ts":
    "pending refresh generations keyed by todo ID, not ptySessionId; removed after completion or reset",
} as const;

function storeFileName(path: string): string {
  return path.replace(/^\.\.\/\.\.\/stores\//, "");
}

function mapStringStoreCandidates(): string[] {
  return Object.entries(STORE_MODULES)
    .map(([path, content]) => [storeFileName(path), content] as const)
    .filter(([path]) => !/\.test\.ts$/.test(path))
    .filter(([, content]) => /\bMap<string,\s*/.test(content))
    .map(([path]) => path)
    .sort();
}

function statusInfo(sessionId: string): TerminalStatusInfo {
  return { sessionId, status: "idle", lastOutputAt: 0, updatedAt: 0 };
}

afterEach(() => {
  useTaskQueueStore.getState().cleanup();
  useTaskQueueStore.setState({
    snapshots: new Map(),
    loadingSessions: new Set(),
    mutatingSessions: new Set(),
    errors: new Map(),
  });
  useContextUsageStore.setState({
    sessionId: null,
    snapshot: null,
    lastReady: null,
    loading: false,
    requestId: 0,
    sessions: new Map(),
  });
  useTerminalStatusStore.setState({ statusMap: new Map() });
  useTerminalInputActivityStore.setState({ entries: {} });
});

describe("sessionScopedResources", () => {
  it("registers every known session-scoped store resource", () => {
    expect(registeredSessionScopedResourceNames()).toEqual(expect.arrayContaining([
      "contextUsage",
      "terminalInputActivity",
      "terminalRestoreLog",
      "terminalStatus",
    ]));
  });

  it("disposes registered per-session state for one session only", () => {
    const cacheEntry = { snapshot: null, lastReady: null, loading: false, requestId: 0 };
    useContextUsageStore.setState({
      sessionId: "s1",
      sessions: new Map([
        ["s1", cacheEntry],
        ["other", cacheEntry],
      ]),
    });
    useTerminalStatusStore.setState({
      statusMap: new Map([
        ["s1", statusInfo("s1")],
        ["other", statusInfo("other")],
      ]),
    });
    useTerminalInputActivityStore.getState().recordInput("s1", "working", 100);
    useTerminalInputActivityStore.getState().recordInput("other", "working", 100);

    disposeSessionScopedResources(asPtySessionId("s1"));

    expect(useContextUsageStore.getState().sessionId).toBeNull();
    expect(useContextUsageStore.getState().sessions.has("s1")).toBe(false);
    expect(useContextUsageStore.getState().sessions.has("other")).toBe(true);
    expect(useTerminalStatusStore.getState().statusMap.has("s1")).toBe(false);
    expect(useTerminalStatusStore.getState().statusMap.has("other")).toBe(true);
    expect(useTerminalInputActivityStore.getState().getEntry("s1")).toBeUndefined();
    expect(useTerminalInputActivityStore.getState().getEntry("other")).toBeDefined();

    useTerminalInputActivityStore.getState().clearSession("other");
  });

  it("keeps every Map<string, store either registered or explicitly exempted", () => {
    const candidates = mapStringStoreCandidates();
    const allowed = [
      ...Object.keys(REGISTERED_SESSION_MAP_STORES),
      ...Object.keys(MAP_STORE_EXEMPTIONS),
    ].sort();

    expect(candidates).toEqual(allowed);
    for (const [file, resourceName] of Object.entries(REGISTERED_SESSION_MAP_STORES)) {
      expect(
        registeredSessionScopedResourceNames(),
        `${file} must self-register ${resourceName}`,
      ).toContain(resourceName);
    }
    for (const [file, reason] of Object.entries(MAP_STORE_EXEMPTIONS)) {
      expect(reason, `${file} exemption needs a reason`).toMatch(/\S/);
    }
  });
});
