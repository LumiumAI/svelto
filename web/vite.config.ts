import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const fengariAssert = fileURLToPath(new URL("./src/fengari-assert.cjs", import.meta.url));

export default defineConfig({
  base: "./",
  // Fengari's luaconf reads process.env before its browser fallback.
  define: { process: "undefined", "process.env": "{}" },
  optimizeDeps: {
    esbuildOptions: { define: { process: "undefined", "process.env": "{}" } },
    include: [
      "shiki/core",
      "shiki/engine/javascript",
      "@shikijs/langs/lua",
      "@shikijs/langs/rust",
      "@shikijs/themes/github-dark",
    ],
  },
  // String/table libraries import all Node-facing libraries just for lua_assert.
  resolve: { alias: [{ find: /^\.\/lualib\.js$/, replacement: fengariAssert }] },
  server: { host: "127.0.0.1", port: 5173 },
  preview: { host: "127.0.0.1", port: 4173 },
});
