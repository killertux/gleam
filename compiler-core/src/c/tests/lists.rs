//! Snapshot coverage for list literals: empty list, fixed-size
//! literals, spread tails, list-typed function arguments / returns,
//! and lists nested inside other aggregates (and vice versa).
//!
//! Each distinct element type produces a `gleam_list_<tag>` struct
//! and a `_cons` helper in the emitted header.

use crate::assert_c;

#[test]
fn empty_list_of_int() {
    assert_c!(
        "pub fn empty() -> List(Int) { [] }
"
    );
}

#[test]
fn list_literal_three_ints() {
    assert_c!(
        "pub fn nums() -> List(Int) { [1, 2, 3] }
"
    );
}

#[test]
fn list_literal_with_spread_tail() {
    assert_c!(
        "pub fn prepend(rest: List(Int)) -> List(Int) { [1, 2, ..rest] }
"
    );
}

#[test]
fn list_typed_argument_and_return() {
    assert_c!(
        "pub fn passthrough(xs: List(String)) -> List(String) { xs }
"
    );
}

#[test]
fn list_of_tuples() {
    // The `#(Int, Int)` tuple typedef must be emitted before the
    // `gleam_list_gleam_tuple2_int_int` body that uses it by value
    // as `head`.
    assert_c!(
        "pub fn pairs() -> List(#(Int, Int)) { [#(1, 2), #(3, 4)] }
"
    );
}

#[test]
fn tuple_holding_list() {
    // Reverse direction: a tuple field holds a list pointer, so the
    // list forward declaration must be visible before the tuple body.
    assert_c!(
        "pub fn snapshot(xs: List(Int)) -> #(List(Int), Int) { #(xs, 0) }
"
    );
}

#[test]
fn nested_list() {
    assert_c!(
        "pub fn matrix() -> List(List(Int)) { [[1, 2], [3], []] }
"
    );
}
