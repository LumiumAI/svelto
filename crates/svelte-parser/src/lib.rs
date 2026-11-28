//! Language-agnostic recursive-descent parser for the Phase 1 `.svelte` syntax.
//!
//! Template structure is parsed here. Host-language expressions remain opaque
//! and are balanced through [`LanguageFrontend`]; `{#each}` headers are parsed
//! by the frontend into the component's shared [`svelte_ast::ExprTable`].

mod parser;
mod scanner;

#[cfg(test)]
mod tests;

pub use svelte_ast::{LanguageFrontend, ParseError, ParsedComponent};

/// Parses a component named `Component`.
pub fn parse(source: &str, frontend: &dyn LanguageFrontend) -> Result<ParsedComponent, ParseError> {
    parse_named(source, "Component", frontend)
}

/// Parses a component with an explicit name for [`ParsedComponent::ast`].
pub fn parse_named(
    source: &str,
    name: impl Into<String>,
    frontend: &dyn LanguageFrontend,
) -> Result<ParsedComponent, ParseError> {
    parser::parse_component(source, name.into(), frontend)
}
