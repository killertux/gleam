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

mod assertions;
mod bindings;
mod bit_arrays;
mod bools;
mod cross_module;
mod case;
mod closures;
mod custom_types;
mod constants;
mod destructure;
mod equality;
mod use_statement;
mod echo;
mod externals;
mod functions;
mod list_extern;
mod lists;
mod module_select;
mod numbers;
mod opaque_type;
mod option;
mod record_update;
mod recursion;
mod result;
mod stdlib;
mod stdlib_tier0;
mod strings;
mod tuple_extern;
mod tuples;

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
fn mangle_ident_unsuffixed_skips_the_keyword_suffix() {
    // Used in glued positions (`<module>__<name>`, `<type>__<variant>`)
    // where the surrounding prefix makes the result a single C
    // identifier, so the keyword check is unnecessary noise.
    assert_eq!(mangle_ident_unsuffixed("double"), "double");
    assert_eq!(mangle_ident_unsuffixed("return"), "return");
    // Character escapes still happen.
    assert!(
        mangle_ident_unsuffixed("foo!")
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    );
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

/// Compile the main module with one or more dependency modules in
/// scope so tests can exercise cross-module imports. Each dep is
/// `(package, module_name, source)`. Returns the main module's
/// `(c_source, h_source)`.
pub(super) fn compile_c_with_deps(
    src: &str,
    deps: Vec<(&str, &str, &str)>,
) -> (String, String) {
    let mut modules = im::HashMap::new();
    let ids = UniqueIdGenerator::new();
    let _ = modules.insert(PRELUDE_MODULE_NAME.into(), crate::type_::build_prelude(&ids));
    let mut direct_dependencies = HashMap::from_iter(vec![]);
    let mut dep_asts: Vec<TypedModule> = Vec::new();

    for (dep_package, dep_name, dep_src) in &deps {
        let mut dep_config = PackageConfig::default();
        dep_config.name = (*dep_package).into();
        let parsed = crate::parse::parse_module(
            Utf8PathBuf::from("test/path"),
            dep_src,
            &WarningEmitter::null(),
        )
        .expect("dep syntax error");
        let mut ast = parsed.module;
        ast.name = (*dep_name).into();
        let line_numbers = LineNumbers::new(dep_src);
        let dep = crate::analyse::ModuleAnalyzerConstructor::<()> {
            target: Target::C,
            ids: &ids,
            origin: Origin::Src,
            importable_modules: &modules,
            warnings: &TypeWarningEmitter::null(),
            direct_dependencies: &HashMap::new(),
            dev_dependencies: &std::collections::HashSet::new(),
            target_support: TargetSupport::NotEnforced,
            package_config: &dep_config,
        }
        .infer_module(ast, line_numbers, "".into())
        .expect("dep should type-check");
        let _ = modules.insert((*dep_name).into(), dep.type_info.clone());
        let _ = direct_dependencies.insert((*dep_package).into(), ());
        dep_asts.push(inline::module(dep, &modules));
    }

    let parsed = crate::parse::parse_module(
        Utf8PathBuf::from("test/path"),
        src,
        &WarningEmitter::null(),
    )
    .expect("syntax error");
    let mut ast = parsed.module;
    ast.name = "my/mod".into();
    let mut config = PackageConfig::default();
    config.name = "thepackage".into();

    let module = crate::analyse::ModuleAnalyzerConstructor::<()> {
        target: Target::C,
        ids: &ids,
        origin: Origin::Src,
        importable_modules: &modules,
        warnings: &TypeWarningEmitter::null(),
        direct_dependencies: &direct_dependencies,
        dev_dependencies: &std::collections::HashSet::new(),
        target_support: TargetSupport::NotEnforced,
        package_config: &config,
    }
    .infer_module(ast, LineNumbers::new(src), "src/module.gleam".into())
    .expect("type checking should succeed");

    let ast = inline::module(module, &modules);
    let line_numbers = LineNumbers::new(src);
    let siblings: Vec<&TypedModule> = dep_asts.iter().collect();
    let compiled = c::module_with_siblings(
        &ast,
        &siblings,
        &line_numbers,
        camino::Utf8Path::new("project/root"),
    );
    (compiled.c_source, compiled.h_source)
}

/// Variant of [`compile_c_with_deps`] that places each dep in a
/// *different package* and threads its typed AST through the new
/// `cross_package` parameter on [`crate::c::module_with_full_context`].
/// Mirrors the production setup where `compile_dependencies` returns
/// dep typed modules to the root-package codegen so it can
/// specialise their generic functions for our concrete call sites.
pub(super) fn compile_c_with_cross_package_deps(
    src: &str,
    deps: Vec<(&str, &str, &str)>,
) -> (String, String) {
    let mut modules = im::HashMap::new();
    let ids = UniqueIdGenerator::new();
    let _ = modules.insert(PRELUDE_MODULE_NAME.into(), crate::type_::build_prelude(&ids));
    let mut direct_dependencies = HashMap::from_iter(vec![]);
    let mut dep_asts: Vec<TypedModule> = Vec::new();

    for (dep_package, dep_name, dep_src) in &deps {
        let mut dep_config = PackageConfig::default();
        dep_config.name = (*dep_package).into();
        let parsed = crate::parse::parse_module(
            Utf8PathBuf::from("test/path"),
            dep_src,
            &WarningEmitter::null(),
        )
        .expect("dep syntax error");
        let mut ast = parsed.module;
        ast.name = (*dep_name).into();
        let line_numbers = LineNumbers::new(dep_src);
        let dep = crate::analyse::ModuleAnalyzerConstructor::<()> {
            target: Target::C,
            ids: &ids,
            origin: Origin::Src,
            importable_modules: &modules,
            warnings: &TypeWarningEmitter::null(),
            direct_dependencies: &HashMap::new(),
            dev_dependencies: &std::collections::HashSet::new(),
            target_support: TargetSupport::NotEnforced,
            package_config: &dep_config,
        }
        .infer_module(ast, line_numbers, "".into())
        .expect("dep should type-check");
        let _ = modules.insert((*dep_name).into(), dep.type_info.clone());
        let _ = direct_dependencies.insert((*dep_package).into(), ());
        dep_asts.push(inline::module(dep, &modules));
    }

    let parsed = crate::parse::parse_module(
        Utf8PathBuf::from("test/path"),
        src,
        &WarningEmitter::null(),
    )
    .expect("syntax error");
    let mut ast = parsed.module;
    ast.name = "my/mod".into();
    let mut config = PackageConfig::default();
    config.name = "thepackage".into();

    let module = crate::analyse::ModuleAnalyzerConstructor::<()> {
        target: Target::C,
        ids: &ids,
        origin: Origin::Src,
        importable_modules: &modules,
        warnings: &TypeWarningEmitter::null(),
        direct_dependencies: &direct_dependencies,
        dev_dependencies: &std::collections::HashSet::new(),
        target_support: TargetSupport::NotEnforced,
        package_config: &config,
    }
    .infer_module(ast, LineNumbers::new(src), "src/module.gleam".into())
    .expect("type checking should succeed");

    let ast = inline::module(module, &modules);
    let line_numbers = LineNumbers::new(src);
    let cross_package: Vec<&TypedModule> = dep_asts.iter().collect();
    let compiled = c::module_with_full_context(
        &ast,
        &[],
        &cross_package,
        &modules,
        &line_numbers,
        camino::Utf8Path::new("project/root"),
    );
    (compiled.c_source, compiled.h_source)
}

/// Like [`compile_c_with_deps`], but bypasses the typed-AST path
/// for dependencies. Cross-package codegen receives only the
/// `ModuleInterface`s — exercising `module_with_context`'s
/// interface-driven type registration.
pub(super) fn compile_c_with_external_deps(
    src: &str,
    deps: Vec<(&str, &str, &str)>,
) -> (String, String) {
    let mut modules = im::HashMap::new();
    let ids = UniqueIdGenerator::new();
    let _ = modules.insert(PRELUDE_MODULE_NAME.into(), crate::type_::build_prelude(&ids));
    let mut direct_dependencies = HashMap::from_iter(vec![]);

    for (dep_package, dep_name, dep_src) in &deps {
        let mut dep_config = PackageConfig::default();
        dep_config.name = (*dep_package).into();
        let parsed = crate::parse::parse_module(
            Utf8PathBuf::from("test/path"),
            dep_src,
            &WarningEmitter::null(),
        )
        .expect("dep syntax error");
        let mut ast = parsed.module;
        ast.name = (*dep_name).into();
        let line_numbers = LineNumbers::new(dep_src);
        let dep = crate::analyse::ModuleAnalyzerConstructor::<()> {
            target: Target::C,
            ids: &ids,
            origin: Origin::Src,
            importable_modules: &modules,
            warnings: &TypeWarningEmitter::null(),
            direct_dependencies: &HashMap::new(),
            dev_dependencies: &std::collections::HashSet::new(),
            target_support: TargetSupport::NotEnforced,
            package_config: &dep_config,
        }
        .infer_module(ast, line_numbers, "".into())
        .expect("dep should type-check");
        let _ = modules.insert((*dep_name).into(), dep.type_info);
        let _ = direct_dependencies.insert((*dep_package).into(), ());
    }

    let parsed = crate::parse::parse_module(
        Utf8PathBuf::from("test/path"),
        src,
        &WarningEmitter::null(),
    )
    .expect("syntax error");
    let mut ast = parsed.module;
    ast.name = "my/mod".into();
    let mut config = PackageConfig::default();
    config.name = "thepackage".into();

    let module = crate::analyse::ModuleAnalyzerConstructor::<()> {
        target: Target::C,
        ids: &ids,
        origin: Origin::Src,
        importable_modules: &modules,
        warnings: &TypeWarningEmitter::null(),
        direct_dependencies: &direct_dependencies,
        dev_dependencies: &std::collections::HashSet::new(),
        target_support: TargetSupport::NotEnforced,
        package_config: &config,
    }
    .infer_module(ast, LineNumbers::new(src), "src/module.gleam".into())
    .expect("type checking should succeed");

    let ast = inline::module(module, &modules);
    let line_numbers = LineNumbers::new(src);
    let compiled = c::module_with_context(
        &ast,
        &[],
        &modules,
        &line_numbers,
        camino::Utf8Path::new("project/root"),
    );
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

/// Like [`assert_c_with_deps!`] but exercises the *interface-only*
/// cross-package code path — dep types resolve through their
/// `ModuleInterface.types_value_constructors`, not through their
/// typed AST.
#[macro_export]
macro_rules! assert_c_with_external_deps {
    ($deps:expr, $src:expr $(,)?) => {{
        let (c_source, h_source) =
            $crate::c::tests::compile_c_with_external_deps($src, $deps);
        let output = format!(
            "----- SOURCE CODE\n{src}\n\n----- COMPILED C (.c)\n{c}\n----- COMPILED C (.h)\n{h}",
            src = $src,
            c = c_source,
            h = h_source,
        );
        insta::assert_snapshot!(insta::internals::AutoName, output, $src);
    }};
}

/// Like [`assert_c_with_deps!`] but exercises the cross-*package*
/// generic-fn specialisation path. Dep typed modules are threaded
/// through [`crate::c::module_with_full_context`]'s `cross_package`
/// parameter so the mono pass can resolve their bodies and emit
/// specialised C in the main module's output.
#[macro_export]
macro_rules! assert_c_with_cross_package_deps {
    ($deps:expr, $src:expr $(,)?) => {{
        let (c_source, h_source) =
            $crate::c::tests::compile_c_with_cross_package_deps($src, $deps);
        let output = format!(
            "----- SOURCE CODE\n{src}\n\n----- COMPILED C (.c)\n{c}\n----- COMPILED C (.h)\n{h}",
            src = $src,
            c = c_source,
            h = h_source,
        );
        insta::assert_snapshot!(insta::internals::AutoName, output, $src);
    }};
}

/// Like [`assert_c!`], but takes one or more dependency modules
/// `(package, name, source)` so the main module can `import` them.
#[macro_export]
macro_rules! assert_c_with_deps {
    ($deps:expr, $src:expr $(,)?) => {{
        let (c_source, h_source) =
            $crate::c::tests::compile_c_with_deps($src, $deps);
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
