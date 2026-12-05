// 插件自带的 vitest 配置（根配置只收 web/**）：
//   npx vitest run --config plugins/drama-studio/vitest.config.ts
import { resolve } from "node:path";
import { defineConfig } from "vitest/config";

export default defineConfig({
  root: __dirname,
  resolve: {
    alias: [{ find: /^@ccpanes\/ui$/, replacement: resolve(__dirname, "../_shared/ui.tsx") }],
  },
  esbuild: { jsx: "automatic" },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}"],
  },
});
