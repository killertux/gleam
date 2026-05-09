//! Tests for the C codegen backend.
//!
//! Layout (mirrors `crate::javascript::tests`):
//!
//! - This file owns the test harness: the [`compile_c`] helper that
//!   parses + type-checks Gleam source, the [`assert_c!`] snapshot macro,
//!   and unit tests for pure helpers (mangling, string escaping).
//! - Each submodule covers a single language feature area:
//!   - [`functions`] — definitions, parameters, header visibility.
//!   - [`numbers`] — int / float arithmetic, division, comparisons.
//!   - [`strings`] — string literals, concatenation, equality.
//!   - [`bools`] — boolean short-circuit, negation, prelude constants.
//!   - [`bindings`] — `let`, blocks.
//!   - [`recursion`] — self-recursive calls (TCO trampoline once added).
//!
//! Submodule snapshots live under `c/snapshots/<feature>__<test>.snap`
//! per insta's `AutoName` convention.

mod bindings;
mod bools;
mod functions;
mod numbers;
mod recursion;
mod strings;

use std::collections::HashMap;

use camino::Utf8PathBuf;

use crate::{
    analyse::TargetSupport,
    ast::TypedModule,
    build::{Origin, Target},
    c,
    config::PackageConfig,
    inline,
    line_numbers::LineNumbers,
    type_::prelude::PRELUDE_MODULE_NAME,
    uid::UniqueIdGenerator,
    warning::{TypeWarningEmitter, WarningEmitter},
};

// ---------------------------------------------------------------------------
// Unit tests for pure helpers
// ---------------------------------------------------------------------------

use c::test_internals::*;

#[test]
fn mangle_module_name_replaces_slash_with_double_underscore() {
    assert_eq!(mangle_module_name("gleam/list"), "gleam__list");
    assert_eq!(mangle_module_name("a/b/c"), "a__b__c");
    assert_eq!(mangle_module_name("simple"), "simple");
}

#[test]
fn mangle_ident_passes_alnum_through() {
    assert_eq!(mangle_ident("hello"), "hello");
    assert_eq!(mangle_ident("hello_world"), "hello_world");
    assert_eq!(mangle_ident("snake42"), "snake42");
}

#[test]
fn mangle_ident_escapes_non_alnum() {
    let mangled = mangle_ident("foo!");
    assert!(mangled.starts_with("foo_"));
    assert!(
        mangled
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    );
}

#[test]
fn mangle_ident_protects_c_keywords() {
    assert_eq!(mangle_ident("int"), "int_g");
    assert_eq!(mangle_ident("return"), "return_g");
    assert_eq!(mangle_ident("while"), "while_g");
}

#[test]
fn string_literal_escapes_quotes_and_backslashes() {
    let rendered = render_string_literal("hello \"world\"\\");
    assert!(rendered.contains("\\\""));
    assert!(rendered.contains("\\\\"));
    assert!(rendered.starts_with("GLEAM_STRING_LITERAL("));
}

#[test]
fn string_literal_escapes_unicode_to_hex_bytes() {
    // U+00E9 (é) is two UTF-8 bytes: 0xC3 0xA9.
    let rendered = render_string_literal("é");
    assert!(rendered.contains("\\xc3"));
    assert!(rendered.contains("\\xa9"));
}

#[test]
fn variable_reference_recognises_prelude_constants() {
    assert_eq!(render_variable_reference("True"), "(gleam_bool_t)true");
    assert_eq!(render_variable_reference("False"), "(gleam_bool_t)false");
    assert_eq!(render_variable_reference("Nil"), "gleam_nil");
    assert_eq!(render_variable_reference("my_var"), "my_var");
}

// ---------------------------------------------------------------------------
// End-to-end pipeline tests
// ---------------------------------------------------------------------------

/// Type-check the given Gleam source under the C target and return the
/// resulting [`TypedModule`]. Mirrors `crate::javascript::tests::compile`
/// but pinned to `Target::C`. Uses an empty dependency set; tests that
/// need to import deps will need their own helper later.
pub(super) fn compile(src: &str) -> TypedModule {
    let mut modules = im::HashMap::new();
    let ids = UniqueIdGenerator::new();
    let _ = modules.insert(PRELUDE_MODULE_NAME.into(), crate::type_::build_prelude(&ids));

    let parsed = crate::parse::parse_module(
        Utf8PathBuf::from("test/path"),
        src,
        &WarningEmitter::null(),
    )
    .expect("syntax error");
    let mut ast = parsed.module;
    ast.name = "my/mod".into();
    let line_numbers = LineNumbers::new(src);
    let mut config = PackageConfig::default();
    config.name = "thepackage".into();

    let module = crate::analyse::ModuleAnalyzerConstructor::<()> {
        target: Target::C,
        ids: &ids,
        origin: Origin::Src,
        importable_modules: &modules,
        warnings: &TypeWarningEmitter::null(),
        direct_dependencies: &HashMap::new(),
        dev_dependencies: &std::collections::HashSet::new(),
        target_support: TargetSupport::NotEnforced,
        package_config: &config,
    }
    .infer_module(ast, line_numbers, "src/module.gleam".into())
    .expect("type checking should succeed");

    inline::module(module, &modules)
}

/// Compile a Gleam source to (c_source, h_source).
pub(super) fn compile_c(src: &str) -> (String, String) {
    let ast = compile(src);
    let line_numbers = LineNumbers::new(src);
    let compiled = c::module(&ast, &line_numbers, camino::Utf8Path::new("project/root"));
    (compiled.c_source, compiled.h_source)
}

/// Snapshot a (source → compiled-C) pair, with the source code echoed
/// at the top so the snapshot is self-describing. Mirrors `assert_js!`.
#[macro_export]
macro_rules! assert_c {
    ($src:expr $(,)?) => {{
        let (c_source, h_source) = $crate::c::tests::compile_c($src);
        let output = format!(
            "----- SOURCE CODE\n{src}\n\n----- COMPILED C (.c)\n{c}\n----- COMPILED C (.h)\n{h}",
            src = $src,
            c = c_source,
            h = h_source,
        );
        insta::assert_snapshot!(insta::internals::AutoName, output, $src);
    }};
}

// Snapshot tests live in submodules (see top of file).
