use std::collections::HashSet;

use camino::Utf8Path;
use ecow::EcoString;

use crate::{
    Error,
    build::{
        self, NullTelemetry, Outcome, PackageCompiler, StaleTracker, Target,
        TargetCodegenConfiguration, Telemetry, package_compiler::Compiled,
    },
    config::PackageConfig,
    error::DefinedModuleOrigin,
    io::{FileSystemReader, FileSystemWriter, memory::InMemoryFileSystem},
    uid::UniqueIdGenerator,
    warning::WarningEmitter,
};

fn compile_modules(
    package_name: &str,
    module: &str,
    existing_modules: Vec<(&str, &str)>,
) -> Outcome<Compiled, Error> {
    let mut fs = InMemoryFileSystem::new();
    fs.write(
        Utf8Path::new(&format!("/src/{module}.gleam")),
        "pub fn main() -> Nil { Nil }",
    )
    .expect("write module");

    let mut config = PackageConfig::default();
    config.name = package_name.into();

    let compiler = PackageCompiler::new(
        &config,
        build::Mode::Dev,
        Utf8Path::new("/"),
        Utf8Path::new("/out"),
        Utf8Path::new("/lib"),
        &TargetCodegenConfiguration::Erlang { app_file: None },
        UniqueIdGenerator::new(),
        fs,
    );

    let mut already_defined_modules = existing_modules
        .into_iter()
        .map(|(package_name, module_name)| {
            (
                EcoString::from(module_name),
                DefinedModuleOrigin {
                    package_name: EcoString::from(package_name),
                    path: Utf8Path::new(&format!("{package_name}/{module_name}.gleam"))
                        .to_path_buf(),
                },
            )
        })
        .collect();

    compiler.compile(
        &WarningEmitter::null(),
        &mut im::HashMap::new(),
        &mut already_defined_modules,
        &mut StaleTracker::default(),
        &mut HashSet::new(),
        &NullTelemetry,
    )
}

#[test]
pub fn different_packages_defining_duplicate_module() {
    let output = compile_modules("a_package", "a_module", vec![("dep1", "a_module")])
        .into_result()
        .expect_err("should produce an error")
        .pretty_string();

    insta::assert_snapshot!(insta::internals::AutoName, output);
}

#[test]
pub fn same_package_defining_duplicate_module() {
    let output = compile_modules("a_package", "a_module", vec![("a_package", "a_module")])
        .into_result()
        .expect_err("should produce an error")
        .pretty_string();

    insta::assert_snapshot!(insta::internals::AutoName, output);
}

/// Build a C-target package that includes a hand-written sidecar
/// `.c`/`.h` pair under `src/`. The compiler should copy both into
/// the build output (and `cc` would later see the `.c` in its
/// argument list, though we don't invoke it here).
fn compile_c_with_sidecars(
    package_name: &str,
    sidecars: &[(&str, &str)],
) -> (Outcome<Compiled, Error>, InMemoryFileSystem) {
    let fs = InMemoryFileSystem::new();
    fs.write(
        Utf8Path::new(&format!("/src/{package_name}.gleam")),
        // Library module, no `pub fn main` — keeps the cc invocation
        // off the table so the test stays hermetic.
        "pub fn ping() -> Int { 1 }",
    )
    .expect("write module");
    for (path, contents) in sidecars {
        fs.write(Utf8Path::new(&format!("/src/{path}")), contents)
            .expect("write sidecar");
    }

    let mut config = PackageConfig::default();
    config.name = package_name.into();

    let target_config = TargetCodegenConfiguration::C {
        prelude_location: Utf8Path::new("/out").to_path_buf(),
    };
    let compiler = PackageCompiler::new(
        &config,
        build::Mode::Dev,
        Utf8Path::new("/"),
        Utf8Path::new("/out"),
        Utf8Path::new("/lib"),
        &target_config,
        UniqueIdGenerator::new(),
        fs.clone(),
    );

    let outcome = compiler.compile(
        &WarningEmitter::null(),
        &mut im::HashMap::new(),
        &mut im::HashMap::new(),
        &mut StaleTracker::default(),
        &mut HashSet::new(),
        &NullTelemetry,
    );
    (outcome, fs)
}

#[test]
fn c_sidecars_copied_into_build_dir() {
    let (outcome, fs) = compile_c_with_sidecars(
        "pkg",
        &[
            ("helpers.c", "int helper(int x) { return x + 1; }\n"),
            ("helpers.h", "int helper(int x);\n"),
        ],
    );
    let _ = outcome.into_result().expect("compile");
    assert!(fs.is_file(Utf8Path::new("/out/helpers.c")));
    assert!(fs.is_file(Utf8Path::new("/out/helpers.h")));
}

#[test]
fn c_sidecars_in_subdirectories_preserve_layout() {
    let (outcome, fs) = compile_c_with_sidecars(
        "pkg",
        &[("nested/util.c", "void util(void) {}\n")],
    );
    let _ = outcome.into_result().expect("compile");
    assert!(fs.is_file(Utf8Path::new("/out/nested/util.c")));
}
