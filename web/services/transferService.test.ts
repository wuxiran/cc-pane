import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/services/runtime", () => ({
  isTauriRuntime: vi.fn(() => false),
  listenIfTauri: vi.fn(async () => () => {}),
}));

import { deleteTransfer, formatTransferSize, listTransfers, sendToPhone } from "./transferService";

describe("transferService (web runtime)", () => {
  const fetchMock = vi.fn();
  beforeEach(() => {
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
  });
  afterEach(() => vi.unstubAllGlobals());

  it("lists through /api/transfers", async () => {
    fetchMock.mockResolvedValue(new Response(JSON.stringify({ transfers: [{ id: "a" }] }), { status: 200 }));
    await expect(listTransfers()).resolves.toEqual([{ id: "a" }]);
    expect(fetchMock.mock.calls[0][0]).toBe("/api/transfers");
  });

  it("creates and deletes", async () => {
    fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({ id: "n" }), { status: 200 }));
    await sendToPhone("/p/a.pdf", { note: "hi" });
    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe("/api/transfers");
    expect(init.method).toBe("POST");
    expect(JSON.parse(init.body)).toEqual({ path: "/p/a.pdf", deviceId: null, note: "hi", sender: "desktop" });

    fetchMock.mockResolvedValueOnce(new Response(null, { status: 204 }));
    await deleteTransfer("id/1");
    expect(fetchMock.mock.calls[1][0]).toBe("/api/transfers/id%2F1");
    expect(fetchMock.mock.calls[1][1].method).toBe("DELETE");
  });

  it("formats sizes like the backend", () => {
    expect(formatTransferSize(12)).toBe("12 B");
    expect(formatTransferSize(2048)).toBe("2.0 KB");
    expect(formatTransferSize(200 * 1024 * 1024)).toBe("200 MB");
  });
});
