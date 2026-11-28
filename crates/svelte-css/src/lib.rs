//! CSS validation, scoping, and diagnostics.
//!
//! Scoping follows the Svelte model: a class is added to each local compound
//! selector, while selectors inside `:global(...)` are left untouched.

use std::convert::Infallible;
use std::sync::{Arc, RwLock};

use lightningcss::css_modules::{Config as CssModulesConfig, Pattern};
use lightningcss::error::ErrorLocation;
use lightningcss::selector::{Combinator, Component, PseudoClass, Selector, SelectorList};
use lightningcss::stylesheet::{ParserFlags, ParserOptions, PrinterOptions, StyleSheet};
use lightningcss::values::ident::Ident;
use lightningcss::visitor::{Visit, VisitTypes, Visitor};
use svelte_ast::Span;

pub use svelte_ast::{CompileError, Diagnostic, Severity};

/// The result of scoping a CSS stylesheet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopedCss {
    /// The formatted, scoped CSS.
    pub css: String,
    /// Non-fatal diagnostics produced while parsing the stylesheet.
    pub warnings: Vec<Diagnostic>,
}

/// Parse and scope CSS selectors for a Svelte component.
///
/// `scope_class` is a class name without the leading dot, such as
/// `svelte-123abc`. It is added to every local compound selector. Selectors
/// inside `:global(...)` remain global, and keyframe names and keyframe
/// selectors are not scoped.
///
/// Parser failures are returned as [`CompileError`] diagnostics. Recoverable
/// parser diagnostics are returned in [`ScopedCss::warnings`].
pub fn scope_css(source: &str, scope_class: &str) -> Result<ScopedCss, CompileError> {
    if scope_class.is_empty() {
        return Err(CompileError {
            diagnostics: vec![
                Diagnostic::error("CSS scope class must not be empty").with_code("css-scope"),
            ],
        });
    }

    let (mut stylesheet, warnings) = parse_stylesheet(source)?;
    stylesheet
        .visit(&mut ScopeVisitor {
            scope_class: scope_class.to_owned(),
        })
        .expect("the selector visitor is infallible");

    let printed = stylesheet
        .to_css(PrinterOptions {
            minify: false,
            ..PrinterOptions::default()
        })
        .map_err(|error| CompileError {
            diagnostics: vec![diagnostic_from_error(
                source,
                "css-print",
                Severity::Error,
                &error.kind.to_string(),
                error.loc,
            )],
        })?;

    Ok(ScopedCss {
        css: printed.code,
        warnings,
    })
}

/// Validate the syntax of a Svelte stylesheet.
///
/// This accepts Svelte's `:global(...)` selector syntax. Non-fatal parser
/// warnings are not returned; use [`scope_css`] when warnings are needed.
pub fn validate_css(source: &str) -> Result<(), CompileError> {
    parse_stylesheet(source).map(|_| ())
}

fn parse_stylesheet(source: &str) -> Result<(StyleSheet<'_>, Vec<Diagnostic>), CompileError> {
    let warnings = Arc::new(RwLock::new(Vec::new()));
    let options = ParserOptions {
        filename: "<css>".to_owned(),
        // CSS module parsing is used only to recognize :global() and :local().
        // The identity pattern and disabled identifier scoping prevent it from
        // renaming classes, IDs, animations, or other identifiers.
        css_modules: Some(CssModulesConfig {
            pattern: Pattern::parse("[local]").expect("the static CSS module pattern is valid"),
            dashed_idents: false,
            animation: false,
            grid: false,
            custom_idents: false,
            container: false,
            pure: false,
        }),
        error_recovery: false,
        warnings: Some(warnings.clone()),
        flags: ParserFlags::NESTING,
        ..ParserOptions::default()
    };

    let stylesheet = StyleSheet::parse(source, options).map_err(|error| CompileError {
        diagnostics: vec![diagnostic_from_error(
            source,
            "css-parse",
            Severity::Error,
            &error.kind.to_string(),
            error.loc,
        )],
    })?;

    let diagnostics = warnings
        .read()
        .expect("the CSS warning lock is not poisoned")
        .iter()
        .map(|error| {
            diagnostic_from_error(
                source,
                "css-parse-warning",
                Severity::Warning,
                &error.kind.to_string(),
                error.loc.clone(),
            )
        })
        .collect();

    Ok((stylesheet, diagnostics))
}

fn diagnostic_from_error(
    source: &str,
    code: &str,
    severity: Severity,
    message: &str,
    location: Option<ErrorLocation>,
) -> Diagnostic {
    let mut diagnostic = Diagnostic {
        severity,
        code: Some(code.to_owned()),
        message: message.to_owned(),
        span: None,
    };

    if let Some(location) = location {
        diagnostic.span = Some(source_span(source, location));
    }

    diagnostic
}

fn source_span(source: &str, location: ErrorLocation) -> Span {
    let mut line_start = 0;
    for _ in 0..location.line {
        match source[line_start..].find('\n') {
            Some(relative_newline) => line_start += relative_newline + 1,
            None => {
                line_start = source.len();
                break;
            }
        }
    }

    let line_end = source[line_start..]
        .find('\n')
        .map_or(source.len(), |relative_newline| {
            line_start + relative_newline
        });
    let line = &source[line_start..line_end];
    let column = location.column.saturating_sub(1) as usize;
    let prefix_len = line.chars().take(column).map(char::len_utf8).sum::<usize>();
    let start = line_start + prefix_len.min(line.len());
    let end = start + source[start..].chars().next().map_or(0, char::len_utf8);

    Span::new(start, end)
}

struct ScopeVisitor {
    scope_class: String,
}

impl<'i> Visitor<'i> for ScopeVisitor {
    type Error = Infallible;

    fn visit_types(&self) -> VisitTypes {
        VisitTypes::SELECTORS
    }

    fn visit_selector_list(&mut self, selectors: &mut SelectorList<'i>) -> Result<(), Self::Error> {
        for selector in &mut selectors.0 {
            scope_selector(selector, &self.scope_class);
        }
        Ok(())
    }
}

fn scope_selector(selector: &mut Selector<'_>, scope_class: &str) {
    // Selector stores compounds in matching order (right-to-left), but keeps
    // components within each compound in source order. Rebuild in parse order
    // so the class can be inserted before pseudo-classes and pseudo-elements.
    let mut components = Vec::new();
    let mut compound = Vec::new();
    for component in selector.iter_raw_match_order().rev() {
        if let Some(combinator) = component.as_combinator() {
            compound.reverse();
            components.append(&mut compound);
            components.push(Component::Combinator(combinator));
        } else {
            compound.push(component.clone());
        }
    }
    compound.reverse();
    components.append(&mut compound);

    scope_nested_selectors(&mut components, scope_class);
    scope_compounds(&mut components, scope_class);

    *selector = Selector::from(components);
}

fn scope_nested_selectors(components: &mut [Component<'_>], scope_class: &str) {
    for component in components {
        match component {
            Component::Is(selectors)
            | Component::Where(selectors)
            | Component::Has(selectors)
            | Component::Any(_, selectors) => {
                for selector in selectors.iter_mut() {
                    scope_selector(selector, scope_class);
                }
            }
            Component::Negation(selectors) => {
                for selector in selectors.iter_mut() {
                    // Scoping a simple :not() argument would broaden the rule.
                    // Complex arguments look up ancestors, so those need scope.
                    if selector.has_combinator() {
                        scope_selector(selector, scope_class);
                    }
                }
            }
            Component::NonTSPseudoClass(PseudoClass::Local { selector }) => {
                scope_selector(selector, scope_class);
            }
            // A :global() wrapper owns its entire nested selector. The
            // lightningcss printer removes the wrapper without renaming it.
            Component::NonTSPseudoClass(PseudoClass::Global { .. }) => {}
            // Functional pseudo-element arguments and :host() arguments are
            // not local selector targets.
            Component::Slotted(_) | Component::Host(_) | Component::NthOf(_) => {}
            _ => {}
        }
    }
}

fn scope_compounds(components: &mut Vec<Component<'_>>, scope_class: &str) {
    let mut compound_start = 0;
    let mut index = 0;
    let mut previous_combinator = None;

    while index < components.len() {
        if components[index].as_combinator().is_none() {
            index += 1;
            continue;
        }

        let is_pseudo_element_combinator = matches!(
            components[index].as_combinator(),
            Some(Combinator::PseudoElement | Combinator::SlotAssignment | Combinator::Part)
        );
        let has_empty_origin = compound_start == index;
        let is_pseudo_element_compound = matches!(
            previous_combinator,
            Some(Combinator::PseudoElement | Combinator::SlotAssignment | Combinator::Part)
        );

        if is_pseudo_element_compound {
            if compound_start == index {
                components.insert(
                    compound_start,
                    Component::Class(Ident(scope_class.to_owned().into())),
                );
                index += 1;
            }
        } else {
            index += scope_compound(components, compound_start, index, scope_class);
        }

        if is_pseudo_element_combinator && has_empty_origin {
            components.insert(
                index,
                Component::Class(Ident(scope_class.to_owned().into())),
            );
            index += 1;
        }

        previous_combinator = Some(
            components[index]
                .as_combinator()
                .expect("the current component is a combinator"),
        );
        index += 1;
        compound_start = index;
    }

    let is_pseudo_element_compound = matches!(
        previous_combinator,
        Some(Combinator::PseudoElement | Combinator::SlotAssignment | Combinator::Part)
    );

    if is_pseudo_element_compound {
        if compound_start == components.len() {
            components.push(Component::Class(Ident(scope_class.to_owned().into())));
        }
    } else {
        scope_compound(components, compound_start, components.len(), scope_class);
    }
}

fn scope_compound(
    components: &mut Vec<Component<'_>>,
    start: usize,
    end: usize,
    scope_class: &str,
) -> usize {
    if start == end {
        return 0;
    }

    let compound = &components[start..end];
    if compound.iter().any(|component| {
        matches!(
            component,
            Component::NonTSPseudoClass(PseudoClass::Global { .. })
                | Component::Nesting
                | Component::Root
                | Component::Scope
                | Component::Host(_)
        )
    }) {
        return 0;
    }

    // The nested selectors carry the scope for standalone :is()/:where().
    if compound.len() == 1 && matches!(compound[0], Component::Is(_) | Component::Where(_)) {
        return 0;
    }

    // A standalone :local() is scoped recursively rather than receiving a
    // second class on the wrapper itself.
    if compound.iter().any(|component| {
        matches!(
            component,
            Component::NonTSPseudoClass(PseudoClass::Local { .. })
        )
    }) && compound
        .iter()
        .all(|component| is_pseudo_class_component(component))
    {
        return 0;
    }

    let has_namespace = compound.iter().any(|component| {
        matches!(
            component,
            Component::ExplicitAnyNamespace
                | Component::ExplicitNoNamespace
                | Component::DefaultNamespace(_)
                | Component::Namespace(_, _)
        )
    });

    if !has_namespace
        && compound
            .iter()
            .any(|component| matches!(component, Component::ExplicitUniversalType))
        && compound.iter().all(|component| {
            matches!(component, Component::ExplicitUniversalType)
                || is_pseudo_class_component(component)
        })
    {
        let universal = start
            + compound
                .iter()
                .position(|component| matches!(component, Component::ExplicitUniversalType))
                .expect("the compound contains a universal selector");
        components[universal] = Component::Class(Ident(scope_class.to_owned().into()));
        return 0;
    }

    let insert_at = compound
        .iter()
        .rposition(|component| !is_pseudo_class_component(component))
        .map_or(start, |position| start + position + 1);

    components.insert(
        insert_at,
        Component::Class(Ident(scope_class.to_owned().into())),
    );
    1
}

fn is_pseudo_class_component(component: &Component<'_>) -> bool {
    matches!(
        component,
        Component::Negation(_)
            | Component::Nth(_)
            | Component::NthOf(_)
            | Component::NonTSPseudoClass(_)
            | Component::Is(_)
            | Component::Where(_)
            | Component::Has(_)
            | Component::PseudoElement(_)
    )
}
