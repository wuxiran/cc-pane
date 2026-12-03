import { afterEach, describe, expect, it, vi } from "vitest";
import {
  _resetPtyGeometryForTest,
  clearPtyGeometry,
  getPtyGeometry,
  notePtyGeometry,
  notePtyGeometryFromFrame,
  ptyGeometryFromSnapshot,
  subscribePtyGeometry,
} from "./terminalPtyGeometry";
import { parseWebSocketOutput } from "./terminalServiceShared";

describe("terminalPtyGeometry", () => {
  afterEach(() => _resetPtyGeometryForTest());

  it("records the latest grid per session and notifies only on change", () => {
    const listener = vi.fn();
    subscribePtyGeometry(listener);

    notePtyGeometry("s1", 120, 40);
    notePtyGeometry("s1", 120, 40);
    notePtyGeometry("s1", 200, 50);

    expect(getPtyGeometry("s1")).toEqual({ cols: 200, rows: 50 });
    expect(getPtyGeometry("s2")).toBeNull();
    expect(listener).toHaveBeenCalledTimes(2);
    expect(listener).toHaveBeenLastCalledWith("s1", { cols: 200, rows: 50 });
  });

  it("ignores malformed sizes and clears on session dispose", () => {
    notePtyGeometry("s1", 1, 0);
    notePtyGeometry("s1", 80.5, 24);
    expect(getPtyGeometry("s1")).toBeNull();

    notePtyGeometry("s1", 80, 24);
    clearPtyGeometry("s1");
    expect(getPtyGeometry("s1")).toBeNull();
  });

  it("reads geometry carried on output frames", () => {
    notePtyGeometryFromFrame("s1", { cols: 132, rows: 43 });
    notePtyGeometryFromFrame("s1", null);
    notePtyGeometryFromFrame("s1", { cols: "x" });
    expect(getPtyGeometry("s1")).toEqual({ cols: 132, rows: 43 });
  });

  it("derives the PTY grid at snapshot time: last delta resize > delta start > photo", () => {
    const checkpoint = {
      checkpointEpoch: "1",
      anchorSeq: 1,
      snapshotAnsi: "",
      bufferMode: "normal" as const,
      cols: 90,
      rows: 30,
      checkpointedAtMs: 0,
    };
    expect(ptyGeometryFromSnapshot({
      checkpoint,
      deltaGeometry: { cols: 100, rows: 31 },
      deltaResizes: [{ offset: 3, cols: 110, rows: 32 }, { offset: 9, cols: 150, rows: 45 }],
    })).toEqual({ cols: 150, rows: 45 });
    expect(ptyGeometryFromSnapshot({ checkpoint, deltaGeometry: { cols: 100, rows: 31 } }))
      .toEqual({ cols: 100, rows: 31 });
    expect(ptyGeometryFromSnapshot({ checkpoint, deltaGeometry: null })).toEqual({ cols: 90, rows: 30 });
    expect(ptyGeometryFromSnapshot({ checkpoint: null })).toBeNull();
  });

  it("keeps geometry from daemon websocket output frames", () => {
    expect(parseWebSocketOutput(JSON.stringify({ type: "output", data: "x", endSeq: 4, geometry: { cols: 200, rows: 50 } })))
      .toEqual({ data: "x", endSeq: 4, geometry: { cols: 200, rows: 50 } });
    expect(parseWebSocketOutput(JSON.stringify({ type: "output", data: "x" }))).toEqual({ data: "x" });
  });
});
