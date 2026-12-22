// ghostty-web 懒加载边界：ghostty-web 本体与 libghostty-vt WASM 在运行时代码里的唯一取值入口。
//
// 规则（由 ghosttyLazyBoundary.test.ts 钉住）：
//   - 其余文件对 "ghostty-web" 一律 `import type`，取值只能经 loadGhosttyRuntime()；
//   - 默认 xterm 路径从不调用本模块，所以 ghostty chunk 不进首屏、也不随 xterm 终端加载。
//
// 为什么不用 ghostty-web 自带的 init() / Ghostty.load()：它默认 fetch 一个内联的
// `data:application/wasm;base64,…` URL，而 Tauri CSP 的 connect-src 不含 data:，
// 生产包里会被拦。这里改为 fetch 同源的 .wasm 资产（vite `?url`），自己 instantiate
// 后用 `new Ghostty(instance)` 包装——仍是 ghostty-web 的公开 API。
import type * as GhosttyWebModule from "ghostty-web";

export interface GhosttyRuntime {
  module: typeof GhosttyWebModule;
  /** 编译好的 WASM 模块（只编译一次，之后每个终端各自实例化）。 */
  wasmModule: WebAssembly.Module;
  /** WASM 二进制字节数（诊断 / 基准记录用）。 */
  wasmBytes: number;
  /**
   * 为一个终端创建独立的 WASM 实例。
   *
   * 为什么每终端一实例而不是全局共享一个：ghostty-web 0.4.0 下，同一实例里 free()
   * 掉的终端内存会被下一个新终端复用且不清零——新终端里从未写过的格子会读出上一个
   * 终端的残留字符（ghosttyVtCore.test.ts「isolates terminals」用例复现）。独立实例的
   * 线性内存从零开始，且终端销毁后整块内存随实例被 GC 回收（WASM 内存只增不减，
   * 共享实例会被历史上最大的那批终端永久撑大）。实例化一次约 0.1ms、初始内存约 1.2MB。
   */
  createGhostty(): Promise<GhosttyWebModule.Ghostty>;
  /**
   * 同步版本（`new WebAssembly.Instance`）：TerminalEngineFactory.create 必须同步构造。
   * 模块已预编译且只有 ~420KB，远低于浏览器主线程同步实例化的 8MB 限制。
   */
  createGhosttySync(): GhosttyWebModule.Ghostty;
}

export interface LoadGhosttyRuntimeOptions {
  /** 测试 / Node 环境直接注入 WASM 字节，跳过 fetch。 */
  wasmBinary?: ArrayBuffer | Uint8Array;
}

let runtimePromise: Promise<GhosttyRuntime> | null = null;

async function fetchWasmBinary(): Promise<ArrayBuffer> {
  const { default: wasmUrl } = await import("ghostty-web/ghostty-vt.wasm?url");
  const response = await fetch(wasmUrl);
  if (!response.ok) {
    throw new Error(`[ghostty] failed to fetch WASM: ${response.status} ${response.statusText}`);
  }
  return response.arrayBuffer();
}

function wasmImports(memoryRef: { current: WebAssembly.Memory | null }): WebAssembly.Imports {
  const decoder = new TextDecoder();
  return {
    env: {
      log: (ptr: number, len: number) => {
        if (!memoryRef.current) return;
        console.debug("[ghostty-vt]", decoder.decode(new Uint8Array(memoryRef.current.buffer, ptr, len)));
      },
    },
  };
}

export async function instantiateGhostty(
  module: typeof GhosttyWebModule,
  wasmModule: WebAssembly.Module,
): Promise<GhosttyWebModule.Ghostty> {
  const memoryRef: { current: WebAssembly.Memory | null } = { current: null };
  const instance = await WebAssembly.instantiate(wasmModule, wasmImports(memoryRef));
  memoryRef.current = instance.exports.memory as WebAssembly.Memory;
  return new module.Ghostty(instance);
}

export function instantiateGhosttySync(
  module: typeof GhosttyWebModule,
  wasmModule: WebAssembly.Module,
): GhosttyWebModule.Ghostty {
  const memoryRef: { current: WebAssembly.Memory | null } = { current: null };
  const instance = new WebAssembly.Instance(wasmModule, wasmImports(memoryRef));
  memoryRef.current = instance.exports.memory as WebAssembly.Memory;
  return new module.Ghostty(instance);
}

async function loadFresh(options: LoadGhosttyRuntimeOptions): Promise<GhosttyRuntime> {
  const [module, binary] = await Promise.all([
    import("ghostty-web"),
    options.wasmBinary ? Promise.resolve(options.wasmBinary) : fetchWasmBinary(),
  ]);
  const wasmModule = await WebAssembly.compile(binary as BufferSource);
  return {
    module,
    wasmModule,
    wasmBytes: binary.byteLength,
    createGhostty: () => instantiateGhostty(module, wasmModule),
    createGhosttySync: () => instantiateGhosttySync(module, wasmModule),
  };
}

/**
 * 取回（并缓存）ghostty 运行时。N 个终端同时挂载只触发一轮下载 + 编译；
 * 失败不缓存，下次调用重试。注入 wasmBinary 时不走缓存（测试隔离）。
 */
export function loadGhosttyRuntime(options: LoadGhosttyRuntimeOptions = {}): Promise<GhosttyRuntime> {
  if (options.wasmBinary) return loadFresh(options);
  if (!runtimePromise) {
    runtimePromise = loadFresh(options);
    runtimePromise.catch(() => {
      runtimePromise = null;
    });
  }
  return runtimePromise;
}
