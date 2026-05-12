//! Snapshot coverage for function definitions: parameters, return types,
//! header visibility, calls between local functions.

use crate::assert_c;
use super::compile_c;

#[test]
fn function_returning_int_literal() {
    assert_c!(
        "pub fn answer() -> Int {
  42
}
"
    );
}

#[test]
fn function_with_int_parameters_and_addition() {
    assert_c!(
        "pub fn add(a: Int, b: Int) -> Int {
  a + b
}
"
    );
}

#[test]
fn function_returning_nil() {
    assert_c!(
        "pub fn do_nothing() -> Nil {
  Nil
}
"
    );
}

#[test]
fn function_with_call_to_local_function() {
    assert_c!(
        "fn helper(x: Int) -> Int {
  x + 1
}

pub fn use_helper() -> Int {
  helper(10)
}
"
    );
}

#[test]
fn private_function_is_not_in_header() {
    let (_, h) = compile_c(
        "fn private_helper() -> Int {
  1
}

pub fn answer() -> Int {
  private_helper()
}
",
    );
    assert!(!h.contains("private_helper"), "header was: {h}");
    assert!(h.contains("answer"), "header was: {h}");
}

#[test]
fn public_function_is_declared_in_header() {
    let (_, h) = compile_c(
        "pub fn pi() -> Float {
  3.14
}
",
    );
    assert!(h.contains("pi"), "header was: {h}");
    assert!(h.contains("gleam_float_t"), "header was: {h}");
}

#[test]
fn discarded_argument_gets_a_synthesised_name() {
    // The argument is unused (`_`) — the codegen must still emit a
    // valid C parameter name so the function signature parses.
    assert_c!(
        "pub fn ignore_me(_: Int) -> Int {
  0
}
"
    );
}

#[test]
fn multiple_functions_in_same_module() {
    assert_c!(
        "pub fn one() -> Int { 1 }

pub fn two() -> Int { 2 }

pub fn three() -> Int { 3 }
"
    );
}

#[test]
fn generic_function_passthrough() {
    assert_c!(
        "pub fn id(x: a) -> a { x }

pub fn use_int() -> Int { id(42) }

pub fn use_string() -> String { id(\"hi\") }
"
    );
}

#[test]
fn generic_function_calling_generic_function() {
    // `outer` is generic; it calls `id` (also generic) at its own
    // generic parameter type. Specialising `outer<Int>` should
    // emit a body that calls `id<Int>` after substitution.
    assert_c!(
        "pub fn id(x: a) -> a { x }

pub fn outer(x: a) -> a { id(x) }

pub fn use_int() -> Int { outer(7) }
"
    );
}

#[test]
fn generic_function_two_params() {
    // Two type parameters. The body builds a tuple of `(a, b)`,
    // exercising the substitution path inside compound-type
    // construction.
    assert_c!(
        "pub fn pair(x: a, y: b) -> #(a, b) { #(x, y) }

pub fn make() -> #(Int, String) { pair(1, \"hi\") }
"
    );
}
