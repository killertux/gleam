//! Snapshot coverage for closure (`fn(...) -> ...` literal) lowering.
//!
//! Each closure becomes a per-module env struct + thunk function plus
//! a `gleam_closure_t` compound literal at the construction site. Calls
//! to closure-typed values dispatch through a function-pointer cast.

use crate::assert_c;

#[test]
fn closure_no_captures() {
    assert_c!(
        "pub fn make_adder() -> fn(Int, Int) -> Int {
  fn(a, b) { a + b }
}
"
    );
}

#[test]
fn closure_captures_one_int() {
    assert_c!(
        "pub fn adder(x: Int) -> fn(Int) -> Int {
  fn(y) { x + y }
}
"
    );
}

#[test]
fn closure_called_indirectly() {
    assert_c!(
        "pub fn apply(f: fn(Int) -> Int, x: Int) -> Int {
  f(x)
}
"
    );
}

#[test]
fn closure_captures_let_bound_local() {
    assert_c!(
        "pub fn outer(seed: Int) -> fn() -> Int {
  let doubled = seed + seed
  fn() { doubled }
}
"
    );
}

#[test]
fn closure_returning_closure() {
    assert_c!(
        "pub fn add(x: Int) -> fn(Int) -> Int {
  fn(y) { x + y }
}

pub fn use_add() -> Int {
  let plus_three = add(3)
  plus_three(4)
}
"
    );
}
