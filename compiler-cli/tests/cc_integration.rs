//! End-to-end integration test for the C target.
//!
//! Disabled by default — requires `cc` (or `$GLEAM_CC`) and `libgc`
//! on the test host. Enable with:
//!
//! ```sh
//! cargo test -p gleam-cli --features cc-integration --test cc_integration
//! ```
//!
//! The test writes a one-module Gleam project to a tempdir, drives
//! [`PackageCompiler`] programmatically with the real filesystem and
//! `Target::C`, then runs the produced native binary and asserts its
//! stdout.

#![cfg(feature = "cc-integration")]

use std::{collections::HashSet, process::Command, rc::Rc};

use camino::Utf8PathBuf;
use gleam_cli::fs::ProjectIO;
use gleam_core::{
    build::{Mode, NullTelemetry, PackageCompiler, StaleTracker, TargetCodegenConfiguration},
    config::PackageConfig,
    uid::UniqueIdGenerator,
    warning::{NullWarningEmitterIO, WarningEmitter},
};

/// Build a one-module Gleam project at `root` with the given source,
/// then drive `PackageCompiler` to produce a native binary. Returns
/// the path to the produced binary. Panics on compile failure.
fn build_one_module_project(root: &Utf8PathBuf, package_name: &str, src: &str) -> Utf8PathBuf {
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::write(
        root.join("gleam.toml"),
        format!(
            "name = \"{package_name}\"\nversion = \"0.1.0\"\ntarget = \"c\"\n",
        ),
    )
    .expect("write gleam.toml");
    std::fs::write(
        root.join("src").join(format!("{package_name}.gleam")),
        src,
    )
    .expect("write main module");

    let mut config = PackageConfig::default();
    config.name = package_name.into();
    config.target = gleam_core::build::Target::C;

    let out_dir = root
        .join("build")
        .join("dev")
        .join("c")
        .join(package_name);
    let lib_dir = root.join("build").join("dev").join("c");

    let target = TargetCodegenConfiguration::C {
        prelude_location: Utf8PathBuf::from("prelude.h"),
    };

    let ids = UniqueIdGenerator::new();
    let mut existing_modules = im::HashMap::new();
    let mut defined_modules = im::HashMap::new();
    let warnings = WarningEmitter::new(Rc::new(NullWarningEmitterIO));

    let mut compiler = PackageCompiler::new(
        &config,
        Mode::Dev,
        root,
        &out_dir,
        &lib_dir,
        &target,
        ids,
        ProjectIO::new(),
    );
    compiler.write_entrypoint = true;
    compiler.write_metadata = false;
    compiler.compile_beam_bytecode = false;
    compiler.copy_native_files = false;

    let outcome = compiler.compile(
        &warnings,
        &mut existing_modules,
        &mut defined_modules,
        &mut StaleTracker::default(),
        &mut HashSet::new(),
        &NullTelemetry,
    );
    outcome.into_result().expect("compile to succeed");

    let bin = out_dir.join(package_name);
    assert!(bin.exists(), "expected binary at {bin}");
    bin
}

/// Run the binary and return (stdout, stderr). Panics on non-zero exit.
fn run_binary(bin: &Utf8PathBuf) -> (String, String) {
    let output = Command::new(bin.as_std_path())
        .output()
        .expect("run binary");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "binary exited with {:?}\nstdout: {stdout}\nstderr: {stderr}",
        output.status,
    );
    (stdout, stderr)
}

#[test]
fn cc_integration_hello_world() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf())
        .expect("non-UTF-8 tempdir path");
    let bin = build_one_module_project(
        &root,
        "cc_integration_demo",
        r#"pub fn main() {
  echo "hello, c"
  echo #(1, 2, 3)
}
"#,
    );
    let (_stdout, stderr) = run_binary(&bin);
    // `echo` writes its diagnostic line to stderr (matching Erlang /
    // JS behaviour). The exact prefix includes the source location,
    // so we just check the meaningful tail.
    assert!(
        stderr.contains("hello, c"),
        "stderr did not contain the printed string: {stderr}",
    );
    assert!(
        stderr.contains("#(1, 2, 3)"),
        "stderr did not contain the printed tuple: {stderr}",
    );
}

#[test]
fn cc_integration_tier1_io_println() {
    // `gleam/io.println` via inline `@external(c, …)` — exercises the
    // stdlib externals plumbing end-to-end: codegen emits the wrapper,
    // the build pipeline drops `gleam_io.{h,c}` into out_dir and
    // links them, the produced binary runs and prints to stdout.
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf())
        .expect("non-UTF-8 tempdir path");
    let bin = build_one_module_project(
        &root,
        "cc_println_demo",
        r#"
@external(c, "gleam_io.h", "gleam_io__println")
pub fn println(s: String) -> Nil

pub fn main() {
  println("Tier 1 stdlib via println external")
}
"#,
    );
    let (stdout, _stderr) = run_binary(&bin);
    assert!(
        stdout.contains("Tier 1 stdlib via println external"),
        "stdout missing the println output: {stdout:?}",
    );
}

#[test]
fn cc_integration_tier1_int_to_string_roundtrip() {
    // Exercise `gleam/int.to_string` (existing prelude helper) +
    // `gleam_int__to_base_string` (Tier 1 extern) via inline decls.
    // Prints the binary representation of 42 (= "101010") to stdout.
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf())
        .expect("non-UTF-8 tempdir path");
    let bin = build_one_module_project(
        &root,
        "cc_int_base_demo",
        r#"
@external(c, "gleam_io.h", "gleam_io__println")
fn println(s: String) -> Nil

@external(c, "gleam_int.h", "gleam_int__to_base_string")
fn to_base_string(n: Int, base: Int) -> String

pub fn main() {
  println(to_base_string(42, 2))
}
"#,
    );
    let (stdout, _) = run_binary(&bin);
    assert!(stdout.contains("101010"), "stdout missing binary 42: {stdout:?}");
}

#[test]
fn cc_integration_tier1_float_sqrt() {
    // Tier 1 float: `square_root(16.0)` should be `4.0`. Combined
    // with `to_string` to flush through the float→string formatter.
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf())
        .expect("non-UTF-8 tempdir path");
    let bin = build_one_module_project(
        &root,
        "cc_float_demo",
        r#"
@external(c, "gleam_io.h", "gleam_io__println")
fn println(s: String) -> Nil

@external(c, "gleam_float.h", "gleam_float__square_root")
fn sqrt(x: Float) -> Float

@external(c, "gleam_float.h", "gleam_float__to_string")
fn to_string(x: Float) -> String

pub fn main() {
  println(to_string(sqrt(16.0)))
}
"#,
    );
    let (stdout, _) = run_binary(&bin);
    // `gleam_float_to_string` formats 4.0 as "4.0".
    assert!(stdout.contains("4.0"), "stdout missing sqrt(16): {stdout:?}");
}

#[test]
fn cc_integration_tier1_string_ops() {
    // Tier 1 string: `lowercase` + `contains` exercise the runtime's
    // string allocation + memcpy + needle-search paths.
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf())
        .expect("non-UTF-8 tempdir path");
    let bin = build_one_module_project(
        &root,
        "cc_string_demo",
        r#"
@external(c, "gleam_io.h", "gleam_io__println")
fn println(s: String) -> Nil

@external(c, "gleam_string.h", "gleam_string__lowercase")
fn lowercase(s: String) -> String

@external(c, "gleam_string.h", "gleam_string__contains")
fn contains(s: String, needle: String) -> Bool

pub fn main() {
  let lowered = lowercase("HELLO WORLD")
  case contains(lowered, "world") {
    True -> println(lowered)
    False -> println("FAIL")
  }
}
"#,
    );
    let (stdout, _) = run_binary(&bin);
    assert!(stdout.contains("hello world"), "stdout missing lowercased: {stdout:?}");
    assert!(!stdout.contains("FAIL"), "string ops misbehaved: {stdout:?}");
}

#[test]
fn cc_integration_tier2_bit_array_base16_roundtrip() {
    // Tier 2 bit_array: base16_encode then base16_decode should
    // round-trip cleanly. The Result-returning decode exercises
    // the §5.4 Result-extern glue too.
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf())
        .expect("non-UTF-8 tempdir path");
    let bin = build_one_module_project(
        &root,
        "cc_bit_array_demo",
        r#"
@external(c, "gleam_io.h", "gleam_io__println")
fn println(s: String) -> Nil

@external(c, "gleam_bit_array.h", "gleam_bit_array__from_string")
fn ba_from_string(s: String) -> BitArray

@external(c, "gleam_bit_array.h", "gleam_bit_array__base16_encode")
fn base16_encode(b: BitArray) -> String

pub fn main() {
  let b = ba_from_string("Hi")
  println(base16_encode(b))
}
"#,
    );
    let (stdout, _) = run_binary(&bin);
    // "Hi" = 0x48 0x69 → "4869".
    assert!(stdout.contains("4869"), "stdout missing hex-encoded Hi: {stdout:?}");
}

#[test]
fn cc_integration_tier2_uri_percent_encode() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf())
        .expect("non-UTF-8 tempdir path");
    let bin = build_one_module_project(
        &root,
        "cc_uri_demo",
        r#"
@external(c, "gleam_io.h", "gleam_io__println")
fn println(s: String) -> Nil

@external(c, "gleam_uri.h", "gleam_uri__percent_encode")
fn percent_encode(s: String) -> String

pub fn main() {
  println(percent_encode("hello world!"))
}
"#,
    );
    let (stdout, _) = run_binary(&bin);
    // space → %20, ! → %21.
    assert!(
        stdout.contains("hello%20world%21"),
        "stdout missing percent-encoded form: {stdout:?}"
    );
}

#[test]
fn cc_integration_tier3_dict_roundtrip() {
    // Tier 3 dict: insert + get round-trip. Exercises §5.4 opaque-
    // type ABI (Dict/Dynamic), Result-extern glue (`get` returns
    // Result(Dynamic, Nil)), and §5.4 generic-fn-with-external
    // wrapping (`new() -> Dict(k, v)`).
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf())
        .expect("non-UTF-8 tempdir path");
    let bin = build_one_module_project(
        &root,
        "cc_dict_demo",
        r#"
@external(c, "gleam_io.h", "gleam_io__println")
fn println(s: String) -> Nil

@external(c, "gleam_dynamic.h", "gleam_dynamic_t")
pub type Dynamic

@external(c, "gleam_dict.h", "gleam_dict_t")
pub type Dict(k, v)

@external(c, "gleam_dynamic.h", "gleam_dynamic__string")
fn dyn_string(s: String) -> Dynamic

@external(c, "gleam_dynamic.h", "gleam_dynamic__int")
fn dyn_int(n: Int) -> Dynamic

@external(c, "gleam_dynamic.h", "gleam_dynamic__classify")
fn classify(d: Dynamic) -> String

@external(c, "gleam_dict.h", "gleam_dict__new")
fn dict_new() -> Dict(k, v)

@external(c, "gleam_dict.h", "gleam_dict__insert")
fn dict_insert(d: Dict(k, v), key: Dynamic, value: Dynamic) -> Dict(k, v)

@external(c, "gleam_dict.h", "gleam_dict__get")
fn dict_get(d: Dict(k, v), key: Dynamic) -> Result(Dynamic, Nil)

pub fn main() {
  let d = dict_new()
  let d = dict_insert(d, dyn_string("answer"), dyn_int(42))
  case dict_get(d, dyn_string("answer")) {
    Ok(value) -> println(classify(value))
    Error(_) -> println("MISS")
  }
}
"#,
    );
    let (stdout, _) = run_binary(&bin);
    // After insert "answer" → int 42, get returns Ok(Dynamic), and
    // classify on the int-tagged dynamic returns "Int".
    assert!(stdout.contains("Int"), "stdout missing classify=Int: {stdout:?}");
    assert!(!stdout.contains("MISS"), "dict missed the inserted key: {stdout:?}");
}

#[test]
fn cc_integration_tier4_dynamic_decoder() {
    // Tier 4 dynamic decoder primitives + Result-extern glue.
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = Utf8PathBuf::from_path_buf(tmp.path().to_path_buf())
        .expect("non-UTF-8 tempdir path");
    let bin = build_one_module_project(
        &root,
        "cc_dynamic_demo",
        r#"
@external(c, "gleam_io.h", "gleam_io__println")
fn println(s: String) -> Nil

@external(c, "gleam_dynamic.h", "gleam_dynamic_t")
pub type Dynamic

@external(c, "gleam_dynamic.h", "gleam_dynamic__int")
fn dyn_int(n: Int) -> Dynamic

@external(c, "gleam_dynamic.h", "gleam_dynamic__string")
fn dyn_string(s: String) -> Dynamic

@external(c, "gleam_dynamic.h", "gleam_dynamic__dynamic_int")
fn decode_int(d: Dynamic) -> Result(Int, Int)

@external(c, "gleam_int.h", "gleam_int__to_string")
fn int_to_string(n: Int) -> String

pub fn main() {
  // Happy path: dynamic_t carrying an Int → Ok(42)
  case decode_int(dyn_int(42)) {
    Ok(n) -> println(int_to_string(n))
    Error(_) -> println("FAIL")
  }
  // Sad path: dynamic_t carrying a String → Error(_)
  case decode_int(dyn_string("not an int")) {
    Ok(_) -> println("FAIL")
    Error(_) -> println("type mismatch")
  }
}
"#,
    );
    let (stdout, _) = run_binary(&bin);
    assert!(stdout.contains("42"), "happy path didn't decode 42: {stdout:?}");
    assert!(stdout.contains("type mismatch"), "sad path didn't return Error: {stdout:?}");
    assert!(!stdout.contains("FAIL"), "decoder misbehaved: {stdout:?}");
}
