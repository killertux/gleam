//! Snapshot coverage for structural equality. Compound types
//! (tuples, lists, user types) now compile their `==` to per-type
//! `*_eq` helpers emitted alongside their typedef; primitives and
//! strings keep their previous lowerings (`==`, `gleam_string_eq`).

use crate::assert_c;

#[test]
fn tuple_equality() {
    assert_c!(
        "pub fn same(a: #(Int, String), b: #(Int, String)) -> Bool {
  a == b
}
"
    );
}

#[test]
fn nested_tuple_equality() {
    assert_c!(
        "pub fn same(a: #(#(Int, Int), Bool), b: #(#(Int, Int), Bool)) -> Bool {
  a == b
}
"
    );
}

#[test]
fn custom_type_equality_single_variant() {
    assert_c!(
        "pub type Pair {
  Pair(a: Int, b: Int)
}

pub fn same(x: Pair, y: Pair) -> Bool {
  x == y
}
"
    );
}

#[test]
fn custom_type_equality_multi_variant() {
    assert_c!(
        "pub type Shape {
  Circle(radius: Float)
  Square(side: Float)
}

pub fn same(a: Shape, b: Shape) -> Bool {
  a == b
}
"
    );
}

#[test]
fn list_equality() {
    assert_c!(
        "pub fn same(a: List(Int), b: List(Int)) -> Bool {
  a == b
}
"
    );
}

#[test]
fn list_of_tuples_equality() {
    assert_c!(
        "pub fn same(a: List(#(Int, Int)), b: List(#(Int, Int))) -> Bool {
  a == b
}
"
    );
}

#[test]
fn not_eq_tuple() {
    assert_c!(
        "pub fn different(a: #(Int, Int), b: #(Int, Int)) -> Bool {
  a != b
}
"
    );
}
