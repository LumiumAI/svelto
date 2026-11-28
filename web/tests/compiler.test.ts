import { describe, expect, it } from "vitest";
import { compileLua, compileRust, normalizeResult } from "../src/compiler";
import { DEFAULT_LUA_SOURCE, DEFAULT_RUST_SOURCE } from "../src/samples";

describe("compiler adapter", () => {
  it("normalizes wasm-bindgen JSON output", () => {
    const result = normalizeResult(
      JSON.stringify({
        files: [{ relative_path: "Counter.lua", contents: "return {}" }],
        css: ".counter {}",
        warnings: [{ message: "careful" }],
      }),
      "lua",
    );

    expect(result).toEqual({
      code: "return {}",
      css: ".counter {}",
      ir: undefined,
      warnings: ["careful"],
      origin: "wasm",
    });
  });

  it("rejects a compiler response without the requested file type", () => {
    expect(() => normalizeResult({ files: [] }, "lua")).toThrow(/\.lua/);
    expect(() => normalizeResult("not json", "lua")).toThrow(/invalid JSON/);
  });

  it("uses the documented development sample only for exact bundled sources", async () => {
    const lua = await compileLua(DEFAULT_LUA_SOURCE);
    expect(lua.origin).toBe("sample");
    expect(lua.code).toContain("function M.mount");
    expect(lua.warnings.join(" ")).toMatch(/WASM package was not loaded/);

    const rust = await compileRust(DEFAULT_RUST_SOURCE);
    expect(rust.origin).toBe("sample");
    expect(rust.code).toContain("Component IR");
    expect(rust.code).toMatch(/not produced by a live rustc execution/);

    await expect(compileLua(`${DEFAULT_LUA_SOURCE}\n<!-- edited -->`)).rejects.toThrow(
      /fallback only runs the unedited Lua sample/,
    );
  });
});
