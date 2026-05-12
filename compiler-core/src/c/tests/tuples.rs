//! Snapshot coverage for tuple literals, tuple indexing, tuple-typed
//! function arguments / returns, and nested tuples. Each distinct
//! tuple shape produces a `typedef struct gleam_tuple<N>_…` in the
//! emitted header.

use crate::assert_c;

#[test]
fn tuple_literal_int_string() {
    assert_c!(
        "pub fn pair() -> #(Int, String) { #(1, \"hi\") }
"
    );
}

#[test]
fn tuple_index_access() {
    assert_c!(
        "pub fn first(p: #(Int, Int)) -> Int { p.0 }

pub fn second(p: #(Int, Int)) -> Int { p.1 }
"
    );
}

#[test]
fn tuple_typed_argument_and_return() {
    // Round-trip through a function whose argument and return are
    // both tuple-typed; the same struct is referenced from the header
    // declaration and the body.
    assert_c!(
        "pub fn swap(p: #(Int, Float)) -> #(Float, Int) { #(p.1, p.0) }
"
    );
}

#[test]
fn nested_tuple() {
    // The inner `#(Int, Int)` and the outer `#(#(Int, Int), Bool)`
    // each get their own typedef.
    assert_c!(
        "pub fn nested() -> #(#(Int, Int), Bool) { #(#(1, 2), True) }
"
    );
}

#[test]
fn three_element_tuple() {
    assert_c!(
        "pub fn triple() -> #(Int, Float, String) {
  #(1, 2.0, \"three\")
}
"
    );
}

#[test]
fn tuple_in_let_binding() {
    assert_c!(
        "pub fn use_pair() -> Int {
  let p = #(10, 20)
  p.0 + p.1
}
"
    );
}
