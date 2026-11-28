import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

const fengariAssert = fileURLToPath(new URL("./src/fengari-assert.cjs", import.meta.url));

export default defineConfig({
  resolve: { alias: [{ find: /^\.\/lualib\.js$/, replacement: fengariAssert }] },
  test: {
    environment: "jsdom",
    include: ["tests/**/*.test.ts"],
    restoreMocks: true,
  },
});
