use svelte_ast::Severity;
use svelte_css::{CompileError, Diagnostic, ScopedCss, scope_css, validate_css};

const SCOPE: &str = "svelte-test";

fn scoped(source: &str) -> ScopedCss {
    let result = scope_css(source, SCOPE).expect("CSS should parse and scope");
    assert!(
        result.warnings.is_empty(),
        "unexpected warnings: {:?}",
        result.warnings
    );
    result
}

#[test]
fn scopes_a_simple_class() {
    let result = scoped(".card { color: red; }");

    assert_eq!(result.css, ".card.svelte-test {\n  color: red;\n}\n");
}

#[test]
fn scopes_elements_classes_descendants_and_pseudos() {
    let result = scoped(
        "button.primary:hover, .parent .child > span, input[type=\"text\"]:focus::placeholder { color: blue; }",
    );

    assert_eq!(
        result.css,
        concat!(
            "button.primary.svelte-test:hover, .parent.svelte-test .child.svelte-test > span.svelte-test, ",
            "input[type=\"text\"].svelte-test:focus::placeholder {\n",
            "  color: #00f;\n",
            "}\n"
        )
    );
}

#[test]
fn scopes_every_selector_in_a_list() {
    let result = scoped(".alpha, #beta, p { margin: 0; }");

    assert_eq!(
        result.css,
        ".alpha.svelte-test, #beta.svelte-test, p.svelte-test {\n  margin: 0;\n}\n"
    );
}

#[test]
fn preserves_global_selectors() {
    let result = scoped(concat!(
        ":global(.reset), :global(.outside .deep), ",
        ".local :global(.inside), :global(.left) + .right { color: red; }"
    ));

    assert_eq!(
        result.css,
        concat!(
            ".reset, .outside .deep, .local.svelte-test .inside, ",
            ".left + .right.svelte-test {\n",
            "  color: red;\n",
            "}\n"
        )
    );
}

#[test]
fn preserves_global_pseudo_selectors() {
    let result = scoped(":global(body.dark .reset:hover) { color: white; }");

    assert_eq!(result.css, "body.dark .reset:hover {\n  color: #fff;\n}\n");
}

#[test]
fn scopes_functional_pseudo_selector_targets() {
    let result = scoped(
        ":is(.one, .two), button:where(.active, .disabled), .item:not(.excluded) { display: block; }",
    );

    assert_eq!(
        result.css,
        concat!(
            ":is(.one.svelte-test, .two.svelte-test), ",
            "button.svelte-test:where(.active.svelte-test, .disabled.svelte-test), ",
            ".item.svelte-test:not(.excluded) {\n",
            "  display: block;\n",
            "}\n"
        )
    );
}

#[test]
fn scopes_pseudo_elements_on_the_originating_element() {
    let result = scoped("a::before, span:hover::after { content: \"x\"; }");

    assert_eq!(
        result.css,
        concat!(
            "a.svelte-test:before, span.svelte-test:hover:after {\n",
            "  content: \"x\";\n",
            "}\n"
        )
    );
}

#[test]
fn scopes_relative_has_selectors_without_scoping_the_implicit_scope() {
    let result = scoped(".parent:has(> .child) { color: red; }");

    assert_eq!(
        result.css,
        ".parent.svelte-test:has( > .child.svelte-test) {\n  color: red;\n}\n"
    );
}

#[test]
fn scopes_a_standalone_pseudo_element() {
    let result = scoped("::before { content: \"x\"; }");

    assert_eq!(result.css, ".svelte-test:before {\n  content: \"x\";\n}\n");
}

#[test]
fn replaces_a_universal_selector_with_the_scope_class() {
    let result = scoped("*, *:hover { box-sizing: border-box; }");

    assert_eq!(
        result.css,
        ".svelte-test, .svelte-test:hover {\n  box-sizing: border-box;\n}\n"
    );
}

#[test]
fn does_not_scope_keyframe_names_or_keyframe_selectors() {
    let result = scoped(concat!(
        "@keyframes fade { from { opacity: 0; } 50%, to { opacity: 1; } } ",
        ".item { animation: fade 1s ease-in-out; }"
    ));

    assert_eq!(
        result.css,
        concat!(
            "@keyframes fade {\n",
            "  from {\n",
            "    opacity: 0;\n",
            "  }\n",
            "\n",
            "  50%, to {\n",
            "    opacity: 1;\n",
            "  }\n",
            "}\n",
            "\n",
            ".item.svelte-test {\n",
            "  animation: 1s ease-in-out fade;\n",
            "}\n"
        )
    );
}

#[test]
fn preserves_nested_at_rules() {
    let result = scoped(concat!(
        "@media (min-width: 10px) {",
        "  @supports (display: grid) {",
        "    .grid { display: grid; }",
        "  }",
        "}",
        "@layer base {",
        "  h1 { font-size: 2rem; }",
        "}"
    ));

    assert_eq!(
        result.css,
        concat!(
            "@media (width >= 10px) {\n",
            "  @supports (display: grid) {\n",
            "    .grid.svelte-test {\n",
            "      display: grid;\n",
            "    }\n",
            "  }\n",
            "}\n",
            "\n",
            "@layer base {\n",
            "  h1.svelte-test {\n",
            "    font-size: 2rem;\n",
            "  }\n",
            "}\n"
        )
    );
}

#[test]
fn preserves_nested_style_rules() {
    let result = scoped(".parent { color: red; &:hover { color: blue; } .child { margin: 0; } }");

    assert_eq!(
        result.css,
        concat!(
            ".parent.svelte-test {\n",
            "  color: red;\n",
            "\n",
            "  &:hover {\n",
            "    color: #00f;\n",
            "  }\n",
            "\n",
            "  & .child.svelte-test {\n",
            "    margin: 0;\n",
            "  }\n",
            "}\n"
        )
    );
}

#[test]
fn returns_parser_errors_as_compile_diagnostics() {
    let source = "@media (min-width: ) { .foo { color: red; } }";
    let error = scope_css(source, SCOPE).expect_err("an incomplete media feature should fail");

    assert_parse_error(&error, source);
    assert!(validate_css(source).is_err());
}

#[test]
fn returns_invalid_selectors_as_compile_diagnostics() {
    let source = ".foo, { color: red; }";
    let error = scope_css(source, SCOPE).expect_err("an empty selector should fail");

    assert_parse_error(&error, source);
}

#[test]
fn validates_global_css_syntax() {
    assert!(validate_css(":global(.reset) { color: red; }").is_ok());
    assert!(validate_css("@media print { p { color: black; } }").is_ok());
}

#[test]
fn exposes_recoverable_parser_warnings() {
    let result = scope_css(".item:unknown-pseudo { color: red; }", SCOPE)
        .expect("unknown pseudo-classes are recoverable");

    assert_eq!(
        result.css,
        ".item.svelte-test:unknown-pseudo {\n  color: red;\n}\n"
    );
    assert_eq!(result.warnings.len(), 1);
    let warning = &result.warnings[0];
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(warning.code.as_deref(), Some("css-parse-warning"));
    assert!(warning.span.is_some());
}

#[test]
fn rejects_an_empty_scope_class() {
    let error: CompileError =
        scope_css(".foo { color: red; }", "").expect_err("a scope class is required");

    assert_eq!(error.diagnostics.len(), 1);
    assert_eq!(error.diagnostics[0].severity, Severity::Error);
    assert_eq!(error.diagnostics[0].code.as_deref(), Some("css-scope"));
}

fn assert_parse_error(error: &CompileError, source: &str) {
    assert_eq!(error.diagnostics.len(), 1);
    let diagnostic: &Diagnostic = &error.diagnostics[0];
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(diagnostic.code.as_deref(), Some("css-parse"));
    assert!(!diagnostic.message.is_empty());
    let span = diagnostic
        .span
        .expect("parser errors should have a source span");
    assert!(span.start <= source.len());
    assert!(span.end <= source.len());
    assert!(span.start <= span.end);
}
