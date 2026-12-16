import { afterEach, describe, expect, it } from "vitest";
import { Terminal } from "@xterm/xterm";
import { SerializeAddon } from "./SerializeAddon";

const terminals: Terminal[] = [];
afterEach(() => terminals.splice(0).forEach((term) => term.dispose()));

function createTerminal(cols = 20, rows = 5) {
  const term = new Terminal({ cols, rows, allowProposedApi: true });
  const serializer = new SerializeAddon();
  term.loadAddon(serializer);
  terminals.push(term);
  return { term, serializer };
}
const write = (term: Terminal, data: string) => new Promise<void>((resolve) => term.write(data, resolve));

async function roundTrip(source: ReturnType<typeof createTerminal>): Promise<Terminal> {
  const { term } = createTerminal(source.term.cols, source.term.rows);
  await write(term, source.serializer.serialize());
  return term;
}

const screen = (term: Terminal) =>
  Array.from({ length: term.rows }, (_, y) =>
    term.buffer.active.getLine(term.buffer.active.baseY + y)!.translateToString(true, 0, term.cols));

function weight(term: Terminal, col: number): string {
  const cell = term.buffer.active.getLine(0)!.getCell(col)!;
  return [cell.isBold() ? "bold" : "", cell.isDim() ? "dim" : ""].filter(Boolean).join("+") || "normal";
}

type LinkInternals = { _core: { _oscLinkService: { getLinkData(id: number): { uri: string } | undefined } } };
function linkAt(term: Terminal, col: number, row = 0): string | undefined {
  const cell = term.buffer.active.getLine(row)!.getCell(col) as unknown as { extended: { urlId: number } };
  return (term as unknown as LinkInternals)._core._oscLinkService.getLinkData(cell.extended.urlId)?.uri;
}

describe("SerializeAddon round trip", () => {
  const styles = { normal: "0", bold: "0;1", dim: "0;2", "bold+dim": "0;1;2" };
  const pairs = Object.keys(styles).flatMap((from) => Object.keys(styles).map((to) => [from, to] as const));
  it.each(pairs)("keeps text weight when %s is followed by %s", async (from, to) => {
    const source = createTerminal();
    // 红色让「恢复默认」走不到整体复位，逐项比较的分支才会被测到。
    const sgr = (key: string) => `\x1b[${styles[key as keyof typeof styles]};31m`;
    await write(source.term, `${sgr(from)}A${sgr(to)}B`);
    const restored = await roundTrip(source);
    expect([weight(restored, 0), weight(restored, 1)]).toEqual([from, to]);
  });

  it("keeps OSC 8 links clickable without leaking into the text after them", async () => {
    const source = createTerminal(40);
    await write(source.term, "\x1b]8;id=x;https://a.test/1;2\x07one\x1b]8;;\x07\x1b]8;;https://b.test\x07two\x1b]8;;\x07 end");
    const restored = await roundTrip(source);
    expect([0, 2, 3, 5, 6, 8].map((col) => linkAt(restored, col))).toEqual([
      "https://a.test/1;2", "https://a.test/1;2", "https://b.test", "https://b.test", undefined, undefined,
    ]);
    await write(restored, "later");
    expect(linkAt(restored, 11)).toBeUndefined();
  });

  it("continues a link that was still open when the snapshot was taken", async () => {
    const source = createTerminal(40);
    await write(source.term, "\x1b]8;;https://a.test\x07half");
    const restored = await roundTrip(source);
    await write(restored, "rest\x1b]8;;\x07!");
    expect([0, 4, 7, 8].map((col) => linkAt(restored, col))).toEqual([
      "https://a.test", "https://a.test", "https://a.test", undefined,
    ]);
  });

  it("does not leak a normal-buffer link into the alternate screen", async () => {
    const source = createTerminal(40);
    await write(source.term, "\x1b]8;;https://a.test\x07link\x1b]8;;\x07\x1b[?1049h\x1b[Htui");
    const restored = await roundTrip(source);
    expect(screen(restored)[0]).toBe("tui");
    expect(linkAt(restored, 0)).toBeUndefined();
  });

  it("does not wrap alternate-screen rows that are wider than a narrowed grid", async () => {
    const source = createTerminal(20);
    await write(source.term, "\x1b[?1049h\x1b[Habcdefghijklmnopqrst\x1b[2;1Hrow2\x1b[3;1Hrow3");
    source.term.resize(10, 5);
    expect(screen(await roundTrip(source))).toEqual(["abcdefghij", "row2", "row3", "", ""]);
  });

  it("blanks a wide glyph cut by the edge instead of pushing it onto the next row", async () => {
    const source = createTerminal(20);
    await write(source.term, "\x1b[?1049h\x1b[H123456789012345678中\x1b[2;1Hrow2");
    source.term.resize(19, 5);
    expect(screen(await roundTrip(source))).toEqual(["123456789012345678", "row2", "", "", ""]);
  });
});
