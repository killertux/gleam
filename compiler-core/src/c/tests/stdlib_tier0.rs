//! Tier 0 verification: pure-Gleam stdlib modules.
//!
//! These modules declare no `@external(c, …)` and either have no
//! externals at all (`gleam/bool`, `gleam/function`, `gleam/order`,
//! `gleam/pair`) or have externals only for other targets with a
//! Gleam-body fallback the C target picks up (`gleam/option` has one
//! such external for `reverse`).
//!
//! Verification consists of: parse + type-check the actual stdlib
//! source under `Target::C`, run C codegen, and assert the generated
//! `.c` is free of `TODO(target-c):` markers — those are emitted
//! wherever the C backend punts on an expression variant.
//!
//! Sources are vendored verbatim under `fixtures/stdlib/` so this
//! test doesn't depend on a build artifact path.

use std::collections::HashMap;

use camino::Utf8PathBuf;

use crate::{
    analyse::TargetSupport,
    build::{Origin, Target},
    c,
    config::PackageConfig,
    inline,
    line_numbers::LineNumbers,
    type_::prelude::PRELUDE_MODULE_NAME,
    uid::UniqueIdGenerator,
    warning::{TypeWarningEmitter, WarningEmitter},
};

/// Type-check the given source under the named module, then run C
/// codegen. Returns the generated `.c` source.
fn compile_named_module(module_name: &str, src: &str) -> String {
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
    ast.name = module_name.into();

    let mut config = PackageConfig::default();
    config.name = "gleam_stdlib".into();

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
    .infer_module(ast, LineNumbers::new(src), "src/module.gleam".into())
    .expect("type checking should succeed");

    let ast = inline::module(module, &modules);
    let line_numbers = LineNumbers::new(src);
    let compiled = c::module(&ast, &line_numbers, camino::Utf8Path::new("project/root"));
    compiled.c_source
}

/// Asserts the produced C is free of unimplemented-expr placeholders.
/// Any `TODO(target-c):` comment means codegen punted on a Gleam
/// expression — a real regression for a Tier 0 module.
fn assert_no_todos(module_name: &str, c_source: &str) {
    assert!(
        !c_source.contains("TODO(target-c):"),
        "stdlib module {module_name} produced unimplemented C placeholders.\n\
         First offending line(s):\n{}",
        c_source
            .lines()
            .filter(|l| l.contains("TODO(target-c):"))
            .take(5)
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn tier0_gleam_bool_compiles_cleanly() {
    let src = include_str!("fixtures/stdlib/bool.gleam");
    let c_source = compile_named_module("gleam/bool", src);
    assert_no_todos("gleam/bool", &c_source);
}

#[test]
fn tier0_gleam_function_compiles_cleanly() {
    let src = include_str!("fixtures/stdlib/function.gleam");
    let c_source = compile_named_module("gleam/function", src);
    assert_no_todos("gleam/function", &c_source);
}

#[test]
fn tier0_gleam_order_compiles_cleanly() {
    let src = include_str!("fixtures/stdlib/order.gleam");
    let c_source = compile_named_module("gleam/order", src);
    assert_no_todos("gleam/order", &c_source);
}

#[test]
fn tier0_gleam_pair_compiles_cleanly() {
    let src = include_str!("fixtures/stdlib/pair.gleam");
    let c_source = compile_named_module("gleam/pair", src);
    assert_no_todos("gleam/pair", &c_source);
}

#[test]
fn tier0_gleam_option_compiles_cleanly() {
    // `gleam/option` declares one `@external(erlang, "lists", "reverse")`
    // with a Gleam-body fallback. The fallback is what the C target
    // picks up since no `@external(c, …)` is declared.
    let src = include_str!("fixtures/stdlib/option.gleam");
    let c_source = compile_named_module("gleam/option", src);
    assert_no_todos("gleam/option", &c_source);
}
