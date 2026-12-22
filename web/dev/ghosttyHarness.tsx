// 终端引擎对照台（仅 dev server）：同一字节流同时喂 xterm（WebGL / DOM）与 ghostty
// （libghostty-vt WASM + Canvas2D），肉眼对比渲染、对比网格文本、跑吞吐 / 帧时间基准。
// 两路都经引擎工厂创建（terminalEngineBoundary 守卫：@xterm 只许出现在 engine/xterm/）。
// 打开：npm run dev 后访问 /web/dev/ghostty-harness.html（不进生产构建入口）。
// 自动化：window.__terminalEngineHarness.runAll() 返回 markdown 基准表。
import { useCallback, useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { ENGINE_FIXTURES } from "./terminalEngineFixtures";
import { formatBenchTable, runBench, type BenchResult } from "./terminalEngineBench";
import { createEnginePane, type HarnessPane, type XtermRendererChoice } from "./ghosttyHarnessPanes";

const COLS = 100;
const ROWS = 30;

interface PanePair {
  xterm: HarnessPane;
  ghostty: HarnessPane;
}

type BenchEngine = "xterm" | "ghostty" | "ghosttyHooks";

function firstDiff(a: string, b: string): string {
  if (a === b) return "identical";
  const left = a.split("\n");
  const right = b.split("\n");
  for (let i = 0; i < Math.max(left.length, right.length); i++) {
    if (left[i] !== right[i]) {
      return `line ${i + 1} differs\n xterm:   ${JSON.stringify(left[i] ?? null)}\n ghostty: ${JSON.stringify(right[i] ?? null)}`;
    }
  }
  return "differs";
}

function Harness() {
  const xtermHost = useRef<HTMLDivElement | null>(null);
  const ghosttyHost = useRef<HTMLDivElement | null>(null);
  const panes = useRef<PanePair | null>(null);
  const [fixtureId, setFixtureId] = useState(ENGINE_FIXTURES[0].id);
  const [renderer, setRenderer] = useState<XtermRendererChoice>("webgl");
  const [chunkKb, setChunkKb] = useState(16);
  const [status, setStatus] = useState("loading engines...");
  const [diff, setDiff] = useState("");
  const [results, setResults] = useState<BenchResult[]>([]);

  const recreate = useCallback(async (ghosttyHooks = false): Promise<PanePair> => {
    panes.current?.xterm.dispose();
    panes.current?.ghostty.dispose();
    panes.current = null;
    if (!xtermHost.current || !ghosttyHost.current) throw new Error("hosts not mounted");
    xtermHost.current.replaceChildren();
    ghosttyHost.current.replaceChildren();
    const [xterm, ghostty] = await Promise.all([
      createEnginePane(xtermHost.current, { kind: "xterm", cols: COLS, rows: ROWS, renderer }),
      createEnginePane(ghosttyHost.current, { kind: "ghostty", cols: COLS, rows: ROWS, withAppHooks: ghosttyHooks }),
    ]);
    panes.current = { xterm, ghostty };
    return panes.current;
  }, [renderer]);

  useEffect(() => {
    recreate(true)
      .then(() => setStatus("ready"))
      .catch((error: unknown) => setStatus(`failed: ${String(error)}`));
    return () => {
      panes.current?.xterm.dispose();
      panes.current?.ghostty.dispose();
      panes.current = null;
    };
  }, [recreate]);

  const replay = useCallback(async () => {
    const fixture = ENGINE_FIXTURES.find((item) => item.id === fixtureId) ?? ENGINE_FIXTURES[0];
    const pair = await recreate(true);
    const data = fixture.build();
    await Promise.all([pair.xterm.writeAll(data), pair.ghostty.writeAll(data)]);
    for (const step of fixture.resizeSteps ?? []) {
      pair.xterm.resize(step.cols, step.rows);
      pair.ghostty.resize(step.cols, step.rows);
    }
    setDiff(firstDiff(pair.xterm.text(), pair.ghostty.text()));
    setStatus(`replayed ${fixture.id} (${data.length} chars)`);
  }, [fixtureId, recreate]);

  // paced：每块之间让出一个宏任务（≈ 真实 PTY 到达节奏，测帧时间 / 卡顿）；
  // burst：一次性写完（测引擎极限吞吐）。
  const benchAll = useCallback(async (mode: "paced" | "burst" = "paced"): Promise<string> => {
    const collected: BenchResult[] = [];
    for (const fixture of ENGINE_FIXTURES.filter((item) => !item.resizeSteps)) {
      const data = fixture.build();
      for (const engine of ["xterm", "ghostty", "ghosttyHooks"] as BenchEngine[]) {
        setStatus(`bench ${engine} / ${fixture.id}...`);
        const pair = await recreate(engine === "ghosttyHooks");
        const pane = engine === "xterm" ? pair.xterm : pair.ghostty;
        collected.push(
          await runBench(
            { name: pane.name, write: pane.write, extraMemoryBytes: pane.extraMemoryBytes },
            {
              fixture: `${fixture.id}/${mode}`,
              data,
              chunkSize: chunkKb * 1024,
              yieldBetweenChunks: mode === "paced",
            },
          ),
        );
        setResults([...collected]);
      }
    }
    const table = formatBenchTable(collected);
    setStatus("bench done");
    return table;
  }, [chunkKb, recreate]);

  useEffect(() => {
    (window as unknown as { __terminalEngineHarness?: unknown }).__terminalEngineHarness = {
      runAll: benchAll,
      replay,
    };
  }, [benchAll, replay]);

  return (
    <div style={{ fontFamily: "system-ui, sans-serif", padding: 12, background: "#11141a", color: "#d7dae0", minHeight: "100vh" }}>
      <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap", marginBottom: 8 }}>
        <strong>Terminal engine harness</strong>
        <select value={fixtureId} onChange={(event) => setFixtureId(event.target.value)}>
          {ENGINE_FIXTURES.map((fixture) => (
            <option key={fixture.id} value={fixture.id}>
              {fixture.label}
            </option>
          ))}
        </select>
        <select value={renderer} onChange={(event) => setRenderer(event.target.value as XtermRendererChoice)}>
          <option value="webgl">xterm: WebGL</option>
          <option value="dom">xterm: DOM</option>
        </select>
        <label>
          chunk KB{" "}
          <input type="number" min={1} max={1024} value={chunkKb} onChange={(event) => setChunkKb(Number(event.target.value) || 16)} style={{ width: 60 }} />
        </label>
        <button type="button" onClick={() => void replay()}>Replay both</button>
        <button type="button" onClick={() => void benchAll("paced")}>Benchmark (paced)</button>
        <button type="button" onClick={() => void benchAll("burst")}>Benchmark (burst)</button>
        <span style={{ opacity: 0.7 }}>{status}</span>
      </div>
      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 12 }}>
        <section>
          <div>xterm.js</div>
          <div ref={xtermHost} style={{ height: 560, overflow: "hidden", background: "#0b0e14" }} />
        </section>
        <section>
          <div>ghostty (libghostty-vt WASM + Canvas)</div>
          <div ref={ghosttyHost} style={{ height: 560, overflow: "hidden", background: "#0b0e14" }} />
        </section>
      </div>
      <pre style={{ whiteSpace: "pre-wrap", fontSize: 12 }}>{diff}</pre>
      <pre style={{ whiteSpace: "pre-wrap", fontSize: 12 }}>{results.length > 0 ? formatBenchTable(results) : ""}</pre>
    </div>
  );
}

const rootElement = document.getElementById("root");
if (rootElement) createRoot(rootElement).render(<Harness />);
