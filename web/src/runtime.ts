import {
  lauxlib,
  lua,
  openLibraries,
  to_jsstring,
  to_luastring,
  type LuaState,
} from "./fengari";
import { DomBridge, type SveltoEvent } from "./dom-bridge";
import preludeSource from "./runtime/prelude.lua?raw";

export interface LuaRuntimeOptions {
  onError?: (message: string) => void;
  chunkName?: string;
}

type Globals = typeof globalThis & {
  __svelto_dom?: DomBridge;
  __svelto_dispatch_to_lua?: (callbackId: number, event: SveltoEvent) => void;
};

export class SveltoLuaRuntime {
  readonly dom: DomBridge;
  private readonly state: LuaState;
  private disposed = false;
  private previousDom?: DomBridge;
  private previousDispatch?: Globals["__svelto_dispatch_to_lua"];
  private dispatchGlobal?: Globals["__svelto_dispatch_to_lua"];

  constructor(host: Node, private readonly options: LuaRuntimeOptions = {}) {
    this.state = lauxlib.luaL_newstate();
    if (!this.state) throw new Error("Fengari could not allocate a Lua state");
    openLibraries(this.state);
    this.dom = new DomBridge(host, (id, event) => this.dispatchFromDom(id, event));
    this.installBridge();
    this.runChunk(preludeSource, "@svelto-runtime.lua");
  }

  executeModule(source: string): void {
    this.assertActive();
    const chunkName = this.options.chunkName ?? "Playground.lua";
    const wrapped = [
      "local __svelto_module = (function()",
      source,
      "end)()",
      `__svelto_mount(__svelto_module, ${this.dom.host})`,
    ].join("\n");
    this.runChunk(wrapped, `@${chunkName}`);
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    let failure: unknown;
    try {
      this.callGlobal("__svelto_dispose_component", []);
    } catch (error) {
      failure = error;
    } finally {
      this.dom.dispose();
      lua.lua_close(this.state);
      this.clearGlobalBridge();
    }
    if (failure !== undefined) throw failure;
  }

  private assertActive(): void {
    if (this.disposed) throw new Error("Cannot use a disposed Lua runtime");
  }

  private installBridge(): void {
    this.setFunction("__svelto_dom_create_element", (state) => {
      const id = this.dom.createElement(stringArgument(state, 1, "tag"));
      lua.lua_pushnumber(state, id);
      return 1;
    });
    this.setFunction("__svelto_dom_create_text", (state) => {
      const id = this.dom.createText(stringArgument(state, 1, "text"));
      lua.lua_pushnumber(state, id);
      return 1;
    });
    this.setFunction("__svelto_dom_create_comment", (state) => {
      const text = lua.lua_isnoneornil(state, 1) ? "" : stringArgument(state, 1, "text");
      const id = this.dom.createComment(text);
      lua.lua_pushnumber(state, id);
      return 1;
    });
    this.setFunction("__svelto_dom_create_anchor", (state) => {
      const id = this.dom.createAnchor();
      lua.lua_pushnumber(state, id);
      return 1;
    });
    this.setVoidFunction("__svelto_dom_append", (state) => {
      this.dom.append(nodeArgument(state, 1), nodeArgument(state, 2));
    });
    this.setVoidFunction("__svelto_dom_before", (state) => {
      this.dom.before(nodeArgument(state, 1), nodeArgument(state, 2), nodeArgument(state, 3));
    });
    this.setVoidFunction("__svelto_dom_set_text", (state) => {
      this.dom.setText(nodeArgument(state, 1), stringArgument(state, 2, "text"));
    });
    this.setVoidFunction("__svelto_dom_set_attr", (state) => {
      const value = lua.lua_isnoneornil(state, 3) ? null : stringArgument(state, 3, "attribute value");
      this.dom.setAttr(nodeArgument(state, 1), stringArgument(state, 2, "attribute name"), value);
    });
    this.setVoidFunction("__svelto_dom_set_class", (state) => {
      const base = lua.lua_isnoneornil(state, 2) ? null : stringArgument(state, 2, "base class");
      const expression = lua.lua_isnoneornil(state, 3) ? null : stringArgument(state, 3, "class expression");
      this.dom.setClass(nodeArgument(state, 1), base, expression);
    });
    this.setVoidFunction("__svelto_dom_toggle_class", (state) => {
      this.dom.toggleClass(
        nodeArgument(state, 1),
        stringArgument(state, 2, "class name"),
        lua.lua_toboolean(state, 3),
      );
    });
    this.setVoidFunction("__svelto_dom_listen", (state) => {
      this.dom.listen(
        nodeArgument(state, 1),
        stringArgument(state, 2, "event name"),
        nodeArgument(state, 3),
      );
    });
    this.setVoidFunction("__svelto_dom_unlisten", (state) => {
      this.dom.unlisten(nodeArgument(state, 1), stringArgument(state, 2, "event name"));
    });
    this.setVoidFunction("__svelto_dom_remove", (state) => {
      this.dom.remove(nodeArgument(state, 1));
    });
    this.setVoidFunction("__svelto_dom_style", (state) => {
      this.dom.injectStyle(stringArgument(state, 1, "style id"), stringArgument(state, 2, "css"));
    });
    this.setVoidFunction("__svelto_dom_remove_style", (state) => {
      this.dom.removeStyle(stringArgument(state, 1, "style id"));
    });
    this.setVoidFunction("__svelto_report_error", (state) => {
      this.options.onError?.(stringArgument(state, 1, "error"));
    });
    this.setVoidFunction("__svelto_log", (state) => {
      console.log(stringArgument(state, 1, "log message"));
    });

    const globals = globalThis as Globals;
    this.previousDom = globals.__svelto_dom;
    this.previousDispatch = globals.__svelto_dispatch_to_lua;
    globals.__svelto_dom = this.dom;
    this.dispatchGlobal = (callbackId, event) => {
      this.dispatchFromDom(callbackId, event);
    };
    globals.__svelto_dispatch_to_lua = this.dispatchGlobal;
  }

  private clearGlobalBridge(): void {
    const globals = globalThis as Globals;
    if (globals.__svelto_dom === this.dom) {
      if (this.previousDom) globals.__svelto_dom = this.previousDom;
      else delete globals.__svelto_dom;
    }
    if (globals.__svelto_dispatch_to_lua === this.dispatchGlobal) {
      if (this.previousDispatch) globals.__svelto_dispatch_to_lua = this.previousDispatch;
      else delete globals.__svelto_dispatch_to_lua;
    }
  }

  private dispatchFromDom(callbackId: number, event: SveltoEvent): void {
    if (this.disposed) return;
    try {
      lua.lua_getglobal(this.state, to_luastring("__svelto_dispatch", true));
      lua.lua_pushnumber(this.state, callbackId);
      lua.lua_pushstring(this.state, to_luastring(event.type));
      pushNullableString(this.state, event.target.value);
      if (event.target.checked === null) lua.lua_pushnil(this.state);
      else lua.lua_pushboolean(this.state, event.target.checked);
      pushNullableString(this.state, event.key);
      lua.lua_pushstring(this.state, to_luastring(event.target.id));
      const status = lua.lua_pcall(this.state, 6, 0, 0);
      if (status !== lua.LUA_OK) throw new Error(this.readError());
    } catch (error) {
      this.options.onError?.(`Lua event error: ${errorMessage(error)}`);
    }
  }

  private setFunction(name: string, fn: (state: LuaState) => number): void {
    lua.lua_pushjsfunction(this.state, (state) => {
      try {
        return fn(state);
      } catch (error) {
        lua.lua_pushstring(
          this.state,
          to_luastring(`${name}: ${errorMessage(error)}`),
        );
        return lua.lua_error(state);
      }
    });
    lua.lua_setglobal(this.state, to_luastring(name, true));
  }

  private setVoidFunction(name: string, fn: (state: LuaState) => void): void {
    this.setFunction(name, (state) => {
      fn(state);
      return 0;
    });
  }

  private callGlobal(name: string, args: Array<string | number | boolean | null>): void {
    lua.lua_getglobal(this.state, to_luastring(name, true));
    for (const arg of args) {
      if (arg === null) lua.lua_pushnil(this.state);
      else if (typeof arg === "number") lua.lua_pushnumber(this.state, arg);
      else if (typeof arg === "boolean") lua.lua_pushboolean(this.state, arg);
      else lua.lua_pushstring(this.state, to_luastring(arg));
    }
    const status = lua.lua_pcall(this.state, args.length, 0, 0);
    if (status !== lua.LUA_OK) throw new Error(this.readError());
  }

  private runChunk(source: string, name: string): void {
    const bytes = to_luastring(source);
    const status = lauxlib.luaL_loadbuffer(this.state, bytes, bytes.length, to_luastring(name));
    if (status !== lua.LUA_OK) throw new Error(this.readError());
    const callStatus = lua.lua_pcall(this.state, 0, 0, 0);
    if (callStatus !== lua.LUA_OK) throw new Error(this.readError());
  }

  private readError(): string {
    const message = to_jsstring(lauxlib.luaL_tolstring(this.state, -1));
    lua.lua_settop(this.state, 0);
    return message ?? "Unknown Lua error";
  }
}

function stringArgument(state: LuaState, index: number, label: string): string {
  const raw = lua.lua_tolstring(state, index);
  const value = raw instanceof Uint8Array ? to_jsstring(raw) : null;
  if (value === null) throw new TypeError(`${label} must be a string`);
  return value;
}

function nodeArgument(state: LuaState, index: number): number {
  const value = lua.lua_tonumber(state, index);
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new TypeError(`argument ${index} must be a numeric DOM handle`);
  }
  return value;
}

function pushNullableString(state: LuaState, value: string | null): void {
  if (value === null) lua.lua_pushnil(state);
  else lua.lua_pushstring(state, to_luastring(value));
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
