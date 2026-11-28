declare module "fengari/src/*.js";

declare module "fengari" {
  export interface LuaState {
    readonly __fengariState: unique symbol;
  }

  type LuaCFunction = (state: LuaState) => number;

  export const lua: {
    readonly LUA_OK: number;
    lua_close(state: LuaState): void;
    lua_getglobal(state: LuaState, name: Uint8Array): void;
    lua_setglobal(state: LuaState, name: Uint8Array): void;
    lua_gettop(state: LuaState): number;
    lua_settop(state: LuaState, index: number): void;
    lua_pushjsfunction(state: LuaState, fn: LuaCFunction): void;
    lua_pushnil(state: LuaState): void;
    lua_pushboolean(state: LuaState, value: boolean): void;
    lua_pushnumber(state: LuaState, value: number): void;
    lua_pushstring(state: LuaState, value: Uint8Array): void;
    lua_pcall(state: LuaState, nargs: number, nresults: number, errfunc: number): number;
    lua_error(state: LuaState): never;
    lua_tolstring(state: LuaState, index: number): Uint8Array | false | null;
    lua_tonumber(state: LuaState, index: number): number | false;
    lua_toboolean(state: LuaState, index: number): boolean;
    lua_isnoneornil(state: LuaState, index: number): boolean;
  };

  export const lauxlib: {
    luaL_newstate(): LuaState;
    luaL_requiref(
      state: LuaState,
      name: Uint8Array,
      open: LuaCFunction,
      global: boolean,
    ): void;
    luaL_loadbuffer(
      state: LuaState,
      source: Uint8Array,
      size: number,
      name: Uint8Array,
    ): number;
    luaL_tolstring(state: LuaState, index: number): Uint8Array;
  };

  export function to_luastring(value: string, cache?: boolean): Uint8Array;
  export function to_jsstring(value: Uint8Array | null): string | null;
}
