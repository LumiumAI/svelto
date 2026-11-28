import init, { mount_counter, unmount_counter } from "./counter-web/counter_web.js";
import wasmUrl from "./counter-web/counter_web_bg.wasm?url";

let ready: Promise<unknown> | undefined;
let generation = 0;

export async function mountCounter(
  element: HTMLElement,
  initial = 0,
): Promise<() => void> {
  const current = ++generation;
  ready ??= init({ module_or_path: wasmUrl }).catch((error: unknown) => {
    ready = undefined;
    throw error;
  });
  await ready;
  if (current !== generation) return () => {};

  mount_counter(element, initial);
  let active = true;
  return () => {
    if (!active || current !== generation) return;
    active = false;
    unmount_counter();
  };
}
