import luaModule from "fengari/src/lua.js";
import lauxlibModule from "fengari/src/lauxlib.js";
import { to_jsstring, to_luastring } from "fengari/src/fengaricore.js";
import baseModule from "fengari/src/lbaselib.js";
import mathModule from "fengari/src/lmathlib.js";
import stringModule from "fengari/src/lstrlib.js";
import tableModule from "fengari/src/ltablib.js";
import utf8Module from "fengari/src/lutf8lib.js";

export const lua = luaModule as typeof import("fengari").lua;
export const lauxlib = lauxlibModule as typeof import("fengari").lauxlib;
export { to_jsstring, to_luastring };
export type LuaState = import("fengari").LuaState;
export type LuaCFunction = (state: LuaState) => number;

export function openLibraries(state: LuaState): void {
  lauxlib.luaL_requiref(state, to_luastring("_G", true), baseModule.luaopen_base, true);
  lauxlib.luaL_requiref(state, to_luastring("math", true), mathModule.luaopen_math, true);
  lauxlib.luaL_requiref(state, to_luastring("string", true), stringModule.luaopen_string, true);
  lauxlib.luaL_requiref(state, to_luastring("table", true), tableModule.luaopen_table, true);
  lauxlib.luaL_requiref(state, to_luastring("utf8", true), utf8Module.luaopen_utf8, true);
}
