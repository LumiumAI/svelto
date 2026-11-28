import { expect, test } from "@playwright/test";

test("compiles and mounts the Lua Counter with the Rust WASM compiler", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator("#status")).toHaveText("Component mounted");
  await expect(page.locator("#origin")).toHaveText("WASM compiler");
  const button = page.locator("#preview button");
  await expect(button).toContainText("0 x 2 = 0");
  await button.click();
  await expect(button).toContainText("1 x 2 = 2");
  await expect(page.locator("#generated")).toContainText("function M.mount");
  await expect(page.locator("#error-panel")).toBeHidden();
});

test("runs the precompiled Rust Counter and shows generated Rust and IR", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator("#status")).toHaveText("Component mounted");
  await page.locator("#language").selectOption("rust");
  await page.locator("#run").click();
  await expect(page.locator("#status")).toHaveText("Rust Counter mounted");
  const button = page.locator("#preview button");
  await expect(button).toContainText("0 x 2 = 0");
  await button.click();
  await expect(button).toContainText("1 x 2 = 2");
  await expect(page.locator("#generated")).toContainText("Component IR");
  await expect(page.locator("#mode-note")).toContainText("precompiled Rust WASM");
  await expect(page.locator("#error-panel")).toBeHidden();
});
