"use strict";

exports.lua_assert = function (condition) {
  if (!condition) throw new Error("Fengari assertion failed");
};
