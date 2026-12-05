import { configDefaults, defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import { resolve } from "path";
import { NODE_ENVIRONMENT_TESTS } from "./vitest.node-env";

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: [
      { find: "@", replacement: resolve(__dirname, "web") },
      // 官方插件共用 UI 小套件（plugins/_shared），插件源码测试用
      { find: /^@ccpanes\/ui$/, replacement: resolve(__dirname, "plugins/_shared/ui.tsx") },
      // 与 vite.config.ts 同口径：lucide-react → 实心款映射层。必须用精确正则，
      // 字符串别名会连 shim 自己引用的 lucide-react/dist/... 深路径一起改写。
      { find: /^lucide-react$/, replacement: resolve(__dirname, "web/components/icons/lucideSolidShim.ts") },
      // monaco-editor 的 package.json 只有 module 字段、没有 main/exports，
      // vite-node 的 SSR 解析会直接拒绝它；而 Vitest 4 对 vi.mock 的模块做导出
      // 形状分析时仍需完成解析。指向 ESM 入口即可（仅测试环境生效，构建走
      // vite.config.ts，不受本别名影响）。
      { find: /^monaco-editor$/, replacement: resolve(__dirname, "node_modules/monaco-editor/esm/vs/editor/editor.main.js") },
    ],
  },
  test: {
    globals: true,
    // 不碰 DOM 的测试跑 node 环境，省掉每个文件新建 jsdom window 的开销；清单与准入
    // 规则见 vitest.node-env.ts。两个项目共用下方 setupFiles / testTimeout / coverage
    // （extends: true 合并根配置）。include 只能写在项目里：数组会被拼接，写在根上
    // 会让每个项目都收全量。
    projects: [
      {
        extends: true,
        test: {
          name: "dom",
          environment: "jsdom",
          // 官方插件的源码测试（plugins/<id>/src/**）与核心一起跑，共用上面的 @ccpanes/ui 别名
          include: ["web/**/*.test.{ts,tsx}", "plugins/**/*.test.{ts,tsx}"],
          exclude: [...configDefaults.exclude, ...NODE_ENVIRONMENT_TESTS],
        },
      },
      {
        extends: true,
        test: {
          name: "node",
          environment: "node",
          include: NODE_ENVIRONMENT_TESTS,
        },
      },
    ],
    // The full Windows coverage job can briefly starve async UI tests while
    // hundreds of files share the runner. Keep a bounded but realistic limit.
    testTimeout: 10_000,
    // setup.ts 对 window / Element 均有 typeof 守卫，node 环境下同样可用。
    setupFiles: ["./web/test/setup.ts"],
    coverage: {
      provider: "v8",
      reporter: ["text", "json", "html"],
      include: ["web/**/*.{ts,tsx}"],
      exclude: [
        "web/test/**",
        "web/**/*.test.{ts,tsx}",
        "web/vite-env.d.ts",
        "web/main.tsx",
        "web/components/ui/**",
      ],
      // 阶梯式防退化：门槛设为当前真实基线，autoUpdate 让覆盖率上升时自动抬高门槛（棘轮），
      // 从而只防退化、随补测逐步收紧，直到重新逼近 80%。基线由 `npm run test:coverage` 实测得出。
      thresholds: {
        autoUpdate: true,
        statements: 79.18,
        branches: 72.22,
        functions: 76.66,
        lines: 81.99,
      },
    },
  },
});