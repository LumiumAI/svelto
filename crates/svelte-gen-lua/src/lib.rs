//! Lua client code generation from [`svelte_ast::ComponentIr`] and the
//! versioned Lua frontend payload.
//!
//! Generated modules expose `M.mount(svelto, parent, props)` and return both a
//! disposable component handle and its fragment roots. Nested components use
//! the same contract, including inside reactive regions.

mod generator;
mod rewrite;

pub use generator::LuaGenerator;
