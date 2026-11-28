import { expect, test } from "@playwright/test";

test("compiles and mounts the Lua Counter with the Rust WASM compiler", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator("#status")).toHaveText("Component mounted");
  await expect(page.locator("#origin")).toHaveText("WASM compiler");
  const button = page.locator("#preview button");
  await expect(button).toContainText("0 x 2 = 0");
  await page.getByRole("tab", { name: "Compiled code" }).click();
  await expect(page.locator("#generated")).toContainText("function M.mount");
  await page.getByRole("tab", { name: "Output" }).click();
  await button.click();
  await expect(button).toContainText("1 x 2 = 2");
  await expect(page.locator("#error-panel")).toBeHidden();
});

test("uses a flat two-pane layout with tabbed results", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/");
  await expect(page.locator(".workspace > .pane")).toHaveCount(2);
  await expect(page.locator("#output-view")).toBeVisible();
  await expect(page.locator("#code-view")).toBeHidden();

  const panelStyle = await page.locator(".result-panel").evaluate((element) => {
    const style = getComputedStyle(element);
    return {
      border: style.borderTopWidth,
      radius: style.borderTopLeftRadius,
      shadow: style.boxShadow,
    };
  });
  expect(panelStyle).toEqual({ border: "0px", radius: "0px", shadow: "none" });

  await page.getByRole("tab", { name: "Compiled code" }).click();
  await expect(page.locator("#code-view")).toBeVisible();
  await expect(page.locator("#output-view")).toBeHidden();
});

test("runs the precompiled Rust Counter and shows generated Rust and IR", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator("#status")).toHaveText("Component mounted");
  await page.locator("#language").selectOption("rust");
  await page.locator("#run").click();
  await expect(page.locator("#status")).toHaveText("Rust Counter mounted");
  const button = page.locator("#preview button");
  await expect(button).toContainText("0 x 2 = 0");
  await page.getByRole("tab", { name: "Compiled code" }).click();
  await expect(page.locator("#generated")).toContainText("Component IR");
  await page.getByRole("tab", { name: "Output" }).click();
  await button.click();
  await expect(button).toContainText("1 x 2 = 2");
  await expect(page.locator("#mode-note")).toContainText("precompiled Rust WASM");
  await expect(page.locator("#error-panel")).toBeHidden();
});
