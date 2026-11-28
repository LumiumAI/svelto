/* tslint:disable */
/* eslint-disable */

/**
 * Disposes any previous component instance and mounts a fresh `Counter`.
 *
 * Throws a `JsValue` error when the backend cannot attach to `element`.
 */
export function mount_counter(element: Element, initial: number): void;

/**
 * Installs readable Rust panics in the browser console before the module is
 * used. `wasm-pack --target web` calls this during module initialization.
 */
export function start(): void;

/**
 * Disposes the current instance, removing its DOM roots and scoped CSS.
 *
 * Safe to call repeatedly and before the first mount.
 */
export function unmount_counter(): void;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly mount_counter: (a: any, b: number) => [number, number];
    readonly start: () => void;
    readonly unmount_counter: () => void;
    readonly wasm_bindgen_305df99ec3a29f0c___convert__closures_____invoke___web_sys_7934fb61bfd2d54e___features__gen_Event__Event______true_: (a: number, b: number, c: any) => void;
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_destroy_closure: (a: number, b: number) => void;
    readonly __externref_table_dealloc: (a: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
